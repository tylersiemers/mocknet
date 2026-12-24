mod built_in;
mod mcp;

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path as FilePath;
use std::task::Poll;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use mocknet_core::ProfileSource;
use mocknet_ssh::{Observer, Options, Server};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tower::ServiceExt;

use super::*;
use crate::file_limit::FileLimit;
use crate::fleet::Setup;
use crate::store::Store;

const BASE: &str = r#"
# A comment to keep.
name: base
vendor: Test
os: TestOS
ansible_network_os: test.test.test
initial_mode: user
modes:
  user: { prompt: "{{ hostname }}>" }
  admin: { prompt: "{{ hostname }}#" }
transitions: [{ from: user, command: enable, to: admin }]
unknown_command: "unknown: {{ command }}"
variables: { color: red, serial: { generate: "S######" } }
commands:
  - { match: show version, output: "version 1, {{ serial }}" }
  - { match: show color, output: "{{ color }}", modes: [user] }
"#;
const CHILD: &str = "{ name: child, extends: base, os: ChildOS }";

struct Api {
    router: Router,
    fleet: Arc<Fleet>,
}

impl Api {
    async fn open(store: Store) -> Self {
        let address = IpAddr::from(Ipv4Addr::LOCALHOST);
        let listen = address;
        Self::open_with(store, Addressing::Port { listen, address }).await
    }

    /// Starts from a database, filling it if it is new.
    async fn open_with(store: Store, addressing: Addressing) -> Self {
        Self::start(store, addressing, &[BASE, CHILD]).await
    }

    /// Starts a release with these built-in profiles.
    async fn release(store: Store, built_in: &[&str]) -> Self {
        let address = IpAddr::from(Ipv4Addr::LOCALHOST);
        let listen = address;
        Self::start(store, Addressing::Port { listen, address }, built_in).await
    }

    async fn start(mut store: Store, addressing: Addressing, built_in: &[&str]) -> Self {
        let profiles = built_in.iter().map(|yaml| {
            let source = ProfileSource::from_yaml(yaml).unwrap();
            (source, (*yaml).to_owned())
        });
        let profiles: Vec<_> = profiles.collect();
        let shipped = profiles
            .iter()
            .map(|(source, yaml)| (source.name().to_owned(), yaml.clone()));
        let shipped = shipped.collect();
        let stored = store.load().await.unwrap();
        let new = stored.is_none();
        let contents = stored
            .unwrap_or_else(|| Fleet::plan(profiles, Vec::new(), Vec::new(), Vec::new()).unwrap());
        let activity = Arc::new(Activity::default());
        let options = Options {
            max_concurrent_handshakes: 8,
        };
        let observer = Arc::clone(&activity) as Arc<dyn Observer>;
        let setup = Setup {
            seed: 1,
            addressing,
            built_in: shipped,
            server: match addressing {
                Addressing::Port { .. } => Server::with_ports(1, options, observer),
                Addressing::Ip { port, .. } => {
                    Server::with_addresses(1, port, options, observer).unwrap()
                }
            },
            file_limit: FileLimit::raise().unwrap(),
        };
        let fleet = Fleet::start(setup, store, contents, new);
        let fleet = fleet.await.unwrap();
        let state = ApiState {
            fleet: Arc::clone(&fleet),
            live: Live::start(Arc::clone(&fleet), Arc::clone(&activity)),
            activity,
        };
        let router = router(state, FilePath::new("no web UI"));
        Self { router, fleet }
    }

    async fn new() -> Self {
        Self::open(Store::in_memory().await.unwrap()).await
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, String) {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX);
        (
            status,
            String::from_utf8(body.await.unwrap().into()).unwrap(),
        )
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()));
        let (status, text) = self.send(request.unwrap()).await;
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status.as_u16(), value)
    }

    async fn get(&self, path: &str) -> Value {
        let (status, value) = self.call("GET", path, Value::Null).await;
        assert_eq!(status, 200, "{path}: {value}");
        value
    }

    async fn yaml(&self, method: &str, path: &str, yaml: &str) -> (u16, Value) {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("content-type", "application/yaml; charset=utf-8")
            .body(Body::from(yaml.to_owned()));
        let (status, text) = self.send(request.unwrap()).await;
        (status.as_u16(), serde_json::from_str(&text).unwrap())
    }

    /// Creates a device that must be possible, and returns it.
    async fn device(&self, body: Value) -> Value {
        let (status, device) = self.call("POST", "/devices", body).await;
        assert_eq!(status, 201, "{device}");
        device
    }

    async fn output(&self, id: u64, command: &str) -> String {
        let path = format!("/devices/{id}/preview");
        let (status, preview) = self
            .call("POST", &path, json!({ "command": command }))
            .await;
        assert_eq!(status, 200, "{preview}");
        preview["output"].as_str().unwrap().to_owned()
    }
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

async fn listens(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).await.is_ok()
}

fn error(value: &Value) -> &str {
    value["error"].as_str().unwrap()
}

#[tokio::test]
async fn a_device_can_be_created_changed_and_deleted() {
    let api = Api::new().await;
    let (port, other_port) = (free_port(), free_port());
    let device = api
        .device(json!({ "hostname": "one", "profile": "child", "port": port, "tags": ["lab"] }))
        .await;
    assert_eq!(
        (&device["id"], &device["os"]),
        (&json!(1), &json!("ChildOS"))
    );
    assert_eq!(device["credentials"], "accept-any");
    assert_eq!(device["values"]["color"], "red");
    assert!(listens(port).await);

    let change = json!({ "hostname": "uno", "port": other_port, "variables": { "color": "blue" } });
    let (status, device) = api.call("PATCH", "/devices/1", change).await;
    assert_eq!((status, &device["hostname"]), (200, &json!("uno")));
    assert_eq!(
        device["tags"],
        json!(["lab"]),
        "not mentioned, so unchanged"
    );
    assert_eq!(api.output(1, "show color").await, "blue\n");
    assert!(!listens(port).await && listens(other_port).await);

    api.call("PATCH", "/devices/1", json!({ "enabled": false }))
        .await;
    assert!(!listens(other_port).await);
    let (status, _) = api
        .call("PATCH", "/devices/1", json!({ "enabled": true }))
        .await;
    assert_eq!(status, 200);
    assert!(listens(other_port).await);

    let (status, _) = api.call("DELETE", "/devices/1", Value::Null).await;
    assert_eq!(status, 204);
    assert!(!listens(other_port).await);
    let (status, body) = api.call("GET", "/devices/1", Value::Null).await;
    assert_eq!(
        (status, error(&body)),
        (404, "there is no device with ID 1")
    );
    let next = api.device(json!({ "hostname": "x", "profile": "base", "port": port }));
    assert_eq!(
        next.await["id"],
        2,
        "IDs, and so serial numbers, are not reused"
    );
}

#[tokio::test]
async fn impossible_devices_are_refused_and_change_nothing() {
    let api = Api::new().await;
    let port = free_port();
    api.device(json!({ "hostname": "one", "profile": "base", "port": port }))
        .await;
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = busy.local_addr().map(|a| (a.port(), busy)).unwrap();
    let free = free_port();
    for (body, status, message) in [
        (
            json!({ "hostname": "one", "profile": "base" }),
            409,
            "named \"one\"",
        ),
        (
            json!({ "hostname": "b", "profile": "base", "port": port }),
            409,
            "belongs to device",
        ),
        (
            json!({ "hostname": "b", "profile": "base", "id": 1, "port": free }),
            409,
            "device ID 1",
        ),
        (
            json!({ "hostname": "b", "profile": "base", "port": busy.0 }),
            409,
            "cannot listen",
        ),
        (
            json!({ "hostname": "b", "profile": "none", "port": free }),
            422,
            "does not exist",
        ),
        (
            json!({ "hostname": "b c", "profile": "base", "port": free }),
            422,
            "without spaces",
        ),
        (
            json!({ "hostname": "b", "profile": "base", "port": 0 }),
            422,
            "port 0",
        ),
        (
            json!({ "hostname": "b", "profile": "base", "tags": ["a;b"] }),
            422,
            "tag",
        ),
        (
            json!({ "hostname": "b", "profile": "base", "color": "x" }),
            422,
            "color",
        ),
        (
            json!({ "hostname": "b", "profile": "base", "port": free,
                "commands": [{ "match": "x", "output": "{{ typo }}" }] }),
            422,
            "`typo` is not defined",
        ),
    ] {
        let (actual, answer) = api.call("POST", "/devices", body.clone()).await;
        assert_eq!(actual, status, "{body}: {answer}");
        assert!(error(&answer).contains(message), "{answer}");
    }
    let change = json!({ "port": busy.0 });
    assert_eq!(api.call("PATCH", "/devices/1", change).await.0, 409);
    assert!(listens(port).await, "the old port still works");
    assert_eq!(api.get("/devices").await["total"], 1);
}

#[tokio::test]
async fn bulk_creation_is_all_or_nothing() {
    let api = Api::new().await;
    let bulk = json!({
        "count": 40, "hostname": "sw-{site}-{n:03}", "placeholders": { "site": ["ams", "fra"] },
        "profiles": { "base": 3, "child": 1 }, "tags": ["load"],
    });
    let (status, created) = api.call("POST", "/devices/bulk", bulk.clone()).await;
    assert_eq!(
        (status, &created["created"]),
        (201, &json!(40)),
        "{created}"
    );
    assert_eq!(
        (&created["first_id"], &created["last_id"]),
        (&json!(1), &json!(40))
    );

    let page = api.get("/devices?profile=child&search=FRA&sort=hostname&descending=true&limit=2");
    let page = page.await;
    assert_eq!(page["total"], 5);
    assert_eq!(page["items"][0]["hostname"], "sw-fra-040");
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    let rest = api.get("/devices?profile=child&search=fra&offset=4").await;
    assert_eq!(rest["items"].as_array().unwrap().len(), 1);

    // Device 40 is taken, so 41 to 44 must not exist either.
    let mut clash = bulk;
    clash["first_id"] = json!(37);
    assert_eq!(api.call("POST", "/devices/bulk", clash).await.0, 409);
    assert_eq!(api.get("/devices").await["total"], 40);

    let (status, _) = api.call("DELETE", "/devices", Value::Null).await;
    assert_eq!(status, 422, "needs a condition");
    let (status, _) = api
        .call("DELETE", "/devices?tag=load&profle=x", Value::Null)
        .await;
    assert_eq!(status, 400, "a misspelled condition");
    let (_, deleted) = api
        .call("DELETE", "/devices?profile=child", Value::Null)
        .await;
    assert_eq!(deleted["deleted"], 10);
    let (_, deleted) = api.call("DELETE", "/devices?all=true", Value::Null).await;
    assert_eq!(deleted["deleted"], 30);
}

#[tokio::test]
async fn custom_commands_win_and_are_checked() {
    let api = Api::new().await;
    api.device(json!({ "hostname": "one", "profile": "child", "port": free_port() }))
        .await;
    let command = json!({ "match": "show version", "output": "mine on {{ hostname }}" });
    let (status, all) = api
        .call("POST", "/devices/1/commands", command.clone())
        .await;
    assert_eq!((status, all), (201, json!([command])));
    assert_eq!(api.output(1, "sh ver").await, "mine on one\n");
    let (status, answer) = api.call("POST", "/devices/1/commands", command).await;
    assert_eq!(status, 422);
    assert!(error(&answer).contains("defined twice"), "{answer}");
    let (status, _) = api.call("PUT", "/devices/1/commands", json!([])).await;
    assert_eq!(status, 200);
    assert!(
        api.output(1, "show version")
            .await
            .starts_with("version 1, S")
    );
}

#[tokio::test]
async fn previews_name_the_level() {
    let api = Api::new().await;
    api.device(json!({ "hostname": "one", "profile": "child", "port": free_port() }))
        .await;
    let preview = async |body: Value| api.call("POST", "/devices/1/preview", body).await;

    let (_, answer) = preview(json!({ "command": "show color" })).await;
    let expected = json!({
        "prompt": "one>", "output": "red\n", "level": "profile", "profile": "base",
        "mode": "user", "exits": false,
    });
    assert_eq!(answer, expected);
    let (_, answer) = preview(json!({ "command": "show color", "mode": "admin" })).await;
    assert_eq!(
        (&answer["level"], &answer["prompt"]),
        (&json!("unknown"), &json!("one#"))
    );
    let (_, answer) = preview(json!({ "command": "enable" })).await;
    assert_eq!(
        (&answer["level"], &answer["mode"]),
        (&json!("built_in"), &json!("admin"))
    );
    let (_, answer) = preview(json!({ "command": "exit" })).await;
    assert_eq!(answer["exits"], true);
    assert_eq!(
        preview(json!({ "command": "x", "mode": "none" })).await.0,
        422
    );
}

#[tokio::test]
async fn profiles_reach_devices_through_their_children() {
    let api = Api::new().await;
    api.device(json!({ "hostname": "one", "profile": "child", "port": free_port() }))
        .await;

    let edited = BASE.replace("version 1", "version 2");
    let (status, answer) = api.yaml("PUT", "/profiles/base", &edited).await;
    assert_eq!(status, 200, "{answer}");
    assert!(api.output(1, "show version").await.starts_with("version 2"));

    let request = Request::get("/api/v1/profiles/base/yaml").body(Body::empty());
    let (_, yaml) = api.send(request.unwrap()).await;
    assert_eq!(yaml, edited, "comments are kept");

    // What the editor of the web UI will do: read, change, send back.
    let mut source = api.get("/profiles/child").await["source"].clone();
    source["variables"] = json!({ "color": "96" });
    let (status, answer) = api.call("PUT", "/profiles/child", source).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(api.output(1, "show color").await, "96\n");
}

#[tokio::test]
async fn harmful_profile_changes_are_refused() {
    let api = Api::new().await;
    let device = json!({
        "hostname": "one", "profile": "child", "port": free_port(),
        "commands": [{ "match": "x", "output": "{{ color }}", "modes": ["admin"] }],
    });
    api.device(device).await;
    let without_color = BASE.replace("color: red, ", "").replace("{{ color }}", "x");
    let typo = BASE.replace("{{ serial }}", "{{ cereal }}");
    let same_name = CHILD.replace("base", "none");
    let clash = BASE
        .replace("name: base", "name: clash")
        .replace("serial: {", "asset: {")
        .replace("{{ serial }}", "{{ asset }}");
    for (method, path, yaml, status, message) in [
        (
            "PUT",
            "/profiles/base",
            without_color.as_str(),
            422,
            "device \"one\"",
        ),
        (
            "PUT",
            "/profiles/base",
            &typo,
            422,
            "`cereal` is not defined",
        ),
        ("PUT", "/profiles/child", &same_name, 422, "does not exist"),
        ("PUT", "/profiles/base", CHILD, 422, "cannot be renamed"),
        ("PUT", "/profiles/new", "name: new", 404, "no profile"),
        ("POST", "/profiles", BASE, 409, "already"),
        ("POST", "/profiles", "name: [", 422, "YAML"),
        ("POST", "/profiles", &clash, 201, ""),
    ] {
        let (actual, answer) = api.yaml(method, path, yaml).await;
        assert_eq!(actual, status, "{path}: {answer}");
        if status != 201 {
            assert!(error(&answer).contains(message), "{answer}");
        }
    }
    // `clash` could produce the serial numbers of `base`, so not in one fleet.
    let device = json!({ "hostname": "two", "profile": "clash", "port": free_port() });
    let (status, answer) = api.call("POST", "/devices", device).await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(
        api.output(1, "show color").await,
        "red\n",
        "nothing changed"
    );

    for name in ["base", "child"] {
        let (status, _) = api
            .call("DELETE", &format!("/profiles/{name}"), Value::Null)
            .await;
        assert_eq!(status, 409, "{name} is in use");
    }
    assert_eq!(
        api.call("DELETE", "/profiles/clash", Value::Null).await.0,
        204
    );
    assert_eq!(api.get("/profiles").await.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn everything_survives_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path: &FilePath = &folder.path().join("test.db");
    let port = free_port();
    let before = {
        let api = Api::open(Store::open(path).await.unwrap()).await;
        let device = json!({
            "hostname": "one", "profile": "child", "port": port, "enabled": false,
            "credentials": { "username": "u", "password": "p" }, "tags": ["a", "b"],
            "variables": { "color": "blue" },
            "commands": [{ "match": { "regex": "x (?P<y>.+)" }, "output": "{{ y }}" }],
        });
        api.device(device).await;
        api.device(json!({ "hostname": "gone", "profile": "base", "port": free_port() }))
            .await;
        api.call("DELETE", "/devices/2", Value::Null).await;
        api.yaml(
            "PUT",
            "/profiles/base",
            &BASE.replace("version 1", "version 2"),
        )
        .await;
        api.get("/devices/1").await
    };
    let api = Api::open(Store::open(path).await.unwrap()).await;
    assert_eq!(api.get("/devices/1").await, before);
    assert_eq!(api.output(1, "x 7").await, "7\n");
    assert!(api.output(1, "show version").await.starts_with("version 2"));
    assert!(!listens(port).await, "still disabled");
    let next = api.device(json!({ "hostname": "x", "profile": "base", "port": free_port() }));
    assert_eq!(next.await["id"], 3, "ID 2 was used before the restart");
}

#[tokio::test]
async fn exports_can_be_loaded_elsewhere() {
    let api = Api::new().await;
    let port = free_port();
    let device = json!({
        "hostname": "one", "profile": "child", "port": port, "tags": ["lab-1"],
        "credentials": { "username": "u", "password": "a,\"b" },
    });
    api.device(device).await;
    api.device(json!({ "hostname": "two", "profile": "base", "port": free_port() }))
        .await;
    let serial = api.get("/devices/1").await["values"]["serial"].clone();
    let serial = serial.as_str().unwrap();

    let csv = api.get("/devices/export?format=csv&tag=lab-1").await;
    let expected = format!(
        "id,hostname,address,port,username,password,vendor,os,profile,enabled,tags,generated_serial\r\n\
         1,one,127.0.0.1,{port},u,\"a,\"\"b\",Test,ChildOS,child,true,lab-1,{serial}\r\n"
    );
    assert_eq!(csv, expected);

    let json = api.get("/devices/export?format=json").await;
    assert_eq!(json[0]["generated"]["serial"], serial);
    assert_eq!(json[1]["username"], "admin", "an example");

    let yaml = api.get("/devices/export?format=ansible").await;
    let inventory: Value = serde_saphyr::from_str(yaml.as_str().unwrap()).unwrap();
    let host = &inventory["all"]["hosts"]["one"];
    assert_eq!(host["ansible_port"], port);
    assert_eq!(host["ansible_network_os"], "test.test.test", "inherited");
    assert_eq!(host["ansible_connection"], "ansible.netcommon.network_cli");
    assert_eq!(
        inventory["all"]["children"]["tag_lab_1"]["hosts"],
        json!({ "one": {} })
    );
    assert_eq!(
        api.call("GET", "/devices/export?format=xml", Value::Null)
            .await
            .0,
        400
    );
}

#[tokio::test]
async fn an_abandoned_request_still_finishes_its_edit() {
    let api = Api::new().await;
    let device = json!({ "hostname": "one", "profile": "base", "port": free_port() });
    let device = serde_json::from_value(device).unwrap();
    let mut create = Box::pin(api.fleet.create(vec![device], Vec::new()));
    // Start the edit, but give up before it can finish.
    let started = std::future::poll_fn(|cx| Poll::Ready(create.as_mut().poll(cx).is_pending()));
    assert!(started.await);
    drop(create);
    // Edits are made one at a time, so this one waits for the first.
    api.device(json!({ "hostname": "two", "profile": "base", "port": free_port() }))
        .await;
    assert_eq!(api.get("/devices").await["total"], 2);
}

#[tokio::test]
async fn live_data_is_available() {
    let api = Api::new().await;
    api.device(json!({ "hostname": "one", "profile": "base", "port": free_port() }))
        .await;
    let request = Request::get("/api/v1/events").body(Body::empty()).unwrap();
    let response = api.router.clone().oneshot(request).await.unwrap();
    let mut events = response.into_body().into_data_stream();
    let first = tokio_stream::StreamExt::next(&mut events);
    let first = tokio::time::timeout(Duration::from_secs(5), first).await;
    let text = String::from_utf8(first.unwrap().unwrap().unwrap().into()).unwrap();
    assert!(
        text.starts_with("event: update\ndata: {\"metrics\":{"),
        "{text}"
    );
    assert!(text.contains("\"sessions\":{\"events\":[]"), "{text}");
    assert!(api.get("/metrics").await["devices"].is_number());
    assert_eq!(api.get("/commands/unmatched").await, json!([]));

    let request = Request::get("/metrics").body(Body::empty()).unwrap();
    let (_, text) = api.send(request).await;
    assert!(
        text.contains("mocknet_devices{enabled=\"true\"} 1\n"),
        "{text}"
    );
    assert!(text.contains("mocknet_command_duration_seconds_bucket{le=\"+Inf\"} 0\n"));
}

#[tokio::test]
async fn the_openapi_description_is_complete() {
    let api = Api::new().await;
    let document = api.get("/openapi.json").await;
    let paths = document["paths"].as_object().unwrap();
    assert!(paths.contains_key("/api/v1/devices/{id}/preview") && paths.contains_key("/metrics"));
    // Every reference must lead somewhere, or generating types fails.
    let text = document.to_string();
    for reference in text.split("\"#/components/schemas/").skip(1) {
        let name = reference.split('"').next().unwrap();
        assert!(!document["components"]["schemas"][name].is_null(), "{name}");
    }
    // Two operations with one ID would get each other's types.
    let mut ids = std::collections::HashSet::new();
    for operation in paths.values().flat_map(|path| path.as_object().unwrap()) {
        let id = operation.1["operationId"].as_str().unwrap();
        assert!(ids.insert(id), "{id}");
    }
    let (status, answer) = api.call("GET", "/nothing", Value::Null).await;
    assert_eq!(status, 404);
    assert!(error(&answer).contains("openapi.json"));
}

/// The web UI's types are generated from this file.
#[test]
fn the_committed_openapi_description_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/openapi.json");
    let committed: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let current = serde_json::to_value(openapi()).unwrap();
    assert!(committed == current, "run `npm run types` in web/");
}

#[tokio::test]
async fn many_devices_are_changed_at_once_or_not_at_all() {
    let api = Api::new().await;
    let ports = [free_port(), free_port(), free_port()];
    for (name, port) in ["one", "two", "three"].iter().zip(ports) {
        api.device(json!({ "hostname": name, "profile": "base", "port": port, "tags": ["old"] }))
            .await;
    }
    let ids = api.get("/devices/ids?search=o").await;
    assert_eq!(ids, json!([1, 2, 3]), "the tag matches too");

    let off =
        json!({ "ids": [1, 2, 2], "enabled": false, "add_tags": ["off"], "remove_tags": ["old"] });
    let (status, answer) = api.call("PATCH", "/devices", off).await;
    assert_eq!((status, &answer["updated"]), (200, &json!(2)));
    assert!(!listens(ports[0]).await && !listens(ports[1]).await);
    assert!(listens(ports[2]).await);
    assert_eq!(api.get("/devices/ids?tag=off").await, json!([1, 2]));
    assert_eq!(
        api.get("/tags").await,
        json!([{ "tag": "off", "devices": 2 }, { "tag": "old", "devices": 1 }])
    );

    // Another program took a port in the meantime.
    let blocker = std::net::TcpListener::bind(("127.0.0.1", ports[1])).unwrap();
    let on = json!({ "ids": [1, 2], "enabled": true });
    assert_eq!(api.call("PATCH", "/devices", on.clone()).await.0, 409);
    assert!(!listens(ports[0]).await);
    assert_eq!(api.get("/devices/ids?enabled=true").await, json!([3]));
    drop(blocker);
    assert_eq!(api.call("PATCH", "/devices", on).await.0, 200);
    assert!(listens(ports[0]).await && listens(ports[1]).await);

    let wrong = json!({ "ids": [1, 9], "enabled": false });
    assert_eq!(api.call("PATCH", "/devices", wrong).await.0, 404);
    assert!(listens(ports[0]).await);
    let wrong = json!({ "ids": [1, 9] });
    assert_eq!(api.call("POST", "/devices/delete", wrong).await.0, 404);
    let (status, answer) = api
        .call("POST", "/devices/delete", json!({ "ids": [1, 3] }))
        .await;
    assert_eq!((status, &answer["deleted"]), (200, &json!(2)));
    assert_eq!(api.get("/devices/ids").await, json!([2]));
}

#[tokio::test]
async fn overridden_commands_are_marked() {
    let api = Api::new().await;
    let child = "{ name: child, extends: base, os: ChildOS, commands: [{ match: show color, output: x, modes: [admin] }] }";
    assert_eq!(api.yaml("PUT", "/profiles/child", child).await.0, 200);
    api.device(json!({
        "hostname": "one", "profile": "child", "port": free_port(),
        // An abbreviation of this in a nearer level wins.
        "commands": [{ "match": "show versions", "output": "mine" }],
    }))
    .await;
    let commands = api.get("/devices/1/effective-commands").await;
    let rows: Vec<_> = commands.as_array().unwrap().iter().collect();
    let row = |i: usize| {
        let row = rows[i];
        (
            row["command"]["match"].as_str().unwrap(),
            row["profile"].as_str(),
            row["overridden"].as_bool().unwrap(),
        )
    };
    assert_eq!(rows.len(), 4);
    assert_eq!(row(0), ("show versions", None, false));
    assert_eq!(row(1), ("show color", Some("child"), false));
    assert_eq!(row(2), ("show version", Some("base"), true));
    assert_eq!(rows[2]["overridden_by"], Value::Null);
    // The child's works in another mode.
    assert_eq!(row(3), ("show color", Some("base"), false));
}

#[tokio::test]
async fn unsaved_profiles_can_be_tried() {
    let api = Api::new().await;
    api.device(json!({
        "hostname": "one", "profile": "base", "port": free_port(),
        "variables": { "color": "green" },
        "commands": [{ "match": "show version", "output": "custom" }],
    }))
    .await;
    let preview = async |yaml: &str, device: Value, command: &str| {
        let body = json!({ "yaml": yaml, "device_id": device, "command": command });
        api.call("POST", "/profiles/preview", body).await
    };
    let draft = BASE.replace("version 1", "version 2 of {{ hostname }}");
    let (status, answer) = preview(&draft, json!(1), "show version").await;
    assert_eq!(status, 200, "{answer}");
    assert!(
        answer["output"]
            .as_str()
            .unwrap()
            .starts_with("version 2 of one, S"),
        "{answer}"
    );
    assert_eq!(answer["modes"], json!(["admin", "user"]));
    let (_, answer) = preview(&draft, json!(1), "show color").await;
    assert_eq!(answer["output"], "green\n");
    let draft = "{ name: new, extends: base }";
    let (_, answer) = preview(draft, Value::Null, "show color").await;
    assert_eq!(
        (&answer["output"], &answer["profile"]),
        (&json!("red\n"), &json!("base"))
    );

    let (status, answer) = preview("{ name: new, extends: nobody }", Value::Null, "x").await;
    assert_eq!(status, 422);
    assert!(error(&answer).contains("nobody"));
    assert_eq!(preview(draft, json!(9), "x").await.0, 404);
    assert_eq!(api.get("/profiles").await.as_array().unwrap().len(), 2);
    assert!(api.output(1, "show version").await.starts_with("custom"));
}

#[tokio::test]
async fn the_web_ui_is_served_next_to_the_api() {
    let folder = tempfile::tempdir().unwrap();
    let web = web::router(folder.path());
    let get = async |path: &str| {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let response = web.clone().oneshot(request).await.unwrap();
        let (status, headers) = (response.status(), response.headers().clone());
        let body = axum::body::to_bytes(response.into_body(), usize::MAX);
        let text = String::from_utf8(body.await.unwrap().into()).unwrap();
        (status.as_u16(), headers, text)
    };
    let (status, _, text) = get("/").await;
    assert_eq!(status, 404);
    assert!(text.contains("npm run build"), "{text}");

    std::fs::write(folder.path().join("index.html"), "home").unwrap();
    std::fs::write(folder.path().join("404.html"), "lost").unwrap();
    std::fs::create_dir(folder.path().join("devices")).unwrap();
    std::fs::write(folder.path().join("devices/index.html"), "devices").unwrap();
    let (status, headers, text) = get("/").await;
    assert_eq!((status, text.as_str()), (200, "home"));
    assert_eq!(headers["cache-control"], "no-cache");
    assert_eq!(headers["x-frame-options"], "DENY");
    assert_eq!(get("/devices/?id=1").await.2, "devices");
    let (status, _, text) = get("/nothing").await;
    assert_eq!((status, text.as_str()), (404, "lost"));
    let (status, _, text) = get("/%2e%2e/Cargo.toml").await;
    assert_eq!((status, text.as_str()), (404, "lost"));
}

async fn policy(api: &Api, body: Value) -> Value {
    let (status, policy) = api.call("POST", "/faults/policies", body).await;
    assert_eq!(status, 201, "{policy}");
    policy
}

#[tokio::test]
async fn fault_policies_reach_devices_by_id_tag_or_fleet() {
    let folder = tempfile::tempdir().unwrap();
    let path: &FilePath = &folder.path().join("test.db");
    let api = Api::open(Store::open(path).await.unwrap()).await;
    for (name, tags) in [("one", json!(["lab"])), ("two", json!([]))] {
        let device = json!({ "hostname": name, "profile": "base", "port": free_port(), "tags": tags, "enabled": false });
        api.device(device).await;
    }
    let slow = json!({ "min_ms": 5, "max_ms": 9 });
    let fleet = policy(
        &api,
        json!({ "name": "all", "fleet": true, "faults": { "delay": slow, "drop_rate": 0.5 } }),
    );
    assert_eq!(fleet.await["reaches"], 2);
    let tag = json!({ "name": "lab only", "tags": ["lab"], "faults": { "drop_rate": 0.1 } });
    assert_eq!(policy(&api, tag.clone()).await["reaches"], 1);

    let one = api.get("/devices/1").await;
    assert_eq!(
        one["faults"]["faults"],
        json!({ "delay": slow, "drop_rate": 0.1 })
    );
    assert_eq!(
        one["faults"]["from"],
        json!({ "delay": "all", "drop_rate": "lab only" })
    );
    assert_eq!(one["has_faults"], true);

    // Tags and memberships count from the moment they change.
    api.call("PATCH", "/devices/2", json!({ "tags": ["lab"] }))
        .await;
    let two = api.get("/devices/2").await;
    assert_eq!(two["faults"]["from"]["drop_rate"], "lab only");
    let exempt = json!({ "name": "none", "faults": {
        "drop_rate": 0.0, "delay": { "min_ms": 0, "max_ms": 0 } } });
    assert_eq!(policy(&api, exempt).await["reaches"], 0);
    let members = "/faults/policies/none/devices";
    let (status, answer) = api.call("PATCH", members, json!({ "add": [2] })).await;
    assert_eq!((status, &answer["devices"]), (200, &json!([2])), "{answer}");
    assert_eq!(api.get("/devices/2").await["has_faults"], false);

    // Everything is still there after a restart.
    let before = api.get("/faults/policies").await;
    assert_eq!(before.as_array().unwrap().len(), 3);
    drop(api);
    let api = Api::open(Store::open(path).await.unwrap()).await;
    assert_eq!(api.get("/faults/policies").await, before);
    assert_eq!(api.get("/devices/1").await["faults"], one["faults"]);
    api.call("DELETE", "/devices/2", Value::Null).await;
    let left = api.get("/faults/policies/none").await;
    assert_eq!(left["devices"], json!([]), "a deleted device is forgotten");

    let mut other = tag.clone();
    other["name"] = json!("other");
    for (method, path, body, status, message) in [
        ("POST", "", tag.clone(), 409, "already"),
        ("PUT", "/lab%20only", other.clone(), 422, "renamed"),
        ("PUT", "/other", other, 404, "no fault policy"),
        (
            "POST",
            "",
            json!({ "name": "x", "faults": {} }),
            422,
            "at least one",
        ),
        (
            "POST",
            "",
            json!({ "name": "x", "faults": { "hang_rate": 2 } }),
            422,
            "hang_rate",
        ),
        (
            "POST",
            "",
            json!({ "name": "x", "faults": { "hang": 1 } }),
            422,
            "hang",
        ),
        (
            "PATCH",
            "/all/devices",
            json!({ "add": [9] }),
            422,
            "device ID 9",
        ),
        ("DELETE", "/other", Value::Null, 404, "no fault policy"),
    ] {
        let path = format!("/faults/policies{path}");
        let (actual, answer) = api.call(method, &path, body).await;
        assert_eq!(actual, status, "{method} {path}: {answer}");
        assert!(error(&answer).contains(message), "{answer}");
    }
    let (status, _) = api
        .call("DELETE", "/faults/policies/all", Value::Null)
        .await;
    assert_eq!(status, 204);
    assert_eq!(
        api.get("/devices/1").await["faults"]["from"],
        json!({ "drop_rate": "lab only" })
    );
}

#[tokio::test]
async fn a_device_that_refuses_everything_closes_its_port() {
    let api = Api::new().await;
    let ports = [free_port(), free_port()];
    for (name, port) in ["one", "two"].iter().zip(ports) {
        api.device(json!({ "hostname": name, "profile": "base", "port": port }))
            .await;
    }
    let refuse = json!({ "name": "down", "devices": [1], "faults": { "refuse_rate": 1.0 } });
    policy(&api, refuse.clone()).await;
    assert!(!listens(ports[0]).await && listens(ports[1]).await);
    assert_eq!(api.get("/devices/1").await["enabled"], true);

    // Another change to the device must not open it.
    api.call("PATCH", "/devices/1", json!({ "hostname": "uno" }))
        .await;
    assert!(!listens(ports[0]).await);

    // Another program took the port, so the device cannot come back.
    let blocker = std::net::TcpListener::bind(("127.0.0.1", ports[0])).unwrap();
    let mut off = refuse;
    off["enabled"] = json!(false);
    let (status, _) = api.call("PUT", "/faults/policies/down", off.clone()).await;
    assert_eq!(status, 409);
    assert_eq!(api.get("/faults/policies/down").await["enabled"], true);
    drop(blocker);
    let (status, answer) = api.call("PUT", "/faults/policies/down", off).await;
    assert_eq!((status, &answer["reaches"]), (200, &json!(0)), "{answer}");
    assert!(listens(ports[0]).await);
}

/// Linux treats all of 127.0.0.0/8 as its own, so this needs no setup.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn devices_have_their_own_addresses_in_ip_mode() {
    let folder = tempfile::tempdir().unwrap();
    let path: &FilePath = &folder.path().join("test.db");
    let port_mode = Api::open(Store::open(path).await.unwrap()).await;
    port_mode
        .device(json!({ "hostname": "old", "profile": "base", "port": free_port() }))
        .await;
    drop(port_mode);

    let port = free_port();
    let addressing = |network: &str| Addressing::Ip {
        network: network.parse().unwrap(),
        port,
    };
    let answers = async |address: &str| {
        let mut stream = TcpStream::connect((address, port)).await.unwrap();
        let mut start = [0; 4];
        let read = tokio::io::AsyncReadExt::read_exact(&mut stream, &mut start).await;
        read.is_ok() && start == *b"SSH-"
    };
    let network = addressing("127.50.0.0/29");
    let api = Api::open_with(Store::open(path).await.unwrap(), network).await;
    assert_eq!(
        api.get("/addressing").await,
        json!({ "mode": "ip", "network": "127.50.0.0/29", "port": port })
    );
    let old = api.get("/devices/1").await;
    assert_eq!(
        (&old["address"], &old["port"]),
        (&json!("127.50.0.1"), &json!(port))
    );
    let device = json!({ "hostname": "b", "profile": "base", "address": "127.50.0.3" });
    api.device(device).await;
    let bulk = json!({ "count": 2, "hostname": "c{n}", "profiles": { "base": 1 } });
    let (_, created) = api.call("POST", "/devices/bulk", bulk.clone()).await;
    assert_eq!(created["first_address"], "127.50.0.2");
    assert_eq!(
        created["last_address"], "127.50.0.4",
        "around the one in use"
    );
    assert!(answers("127.50.0.1").await && answers("127.50.0.3").await);
    assert!(!answers("127.50.0.6").await, "no device has this address");

    let (status, _) = api
        .call("PATCH", "/devices/2", json!({ "address": "127.50.0.6" }))
        .await;
    assert_eq!(status, 200);
    assert!(!answers("127.50.0.3").await && answers("127.50.0.6").await);
    api.call("PATCH", "/devices/2", json!({ "enabled": false }))
        .await;
    assert!(!answers("127.50.0.6").await);
    assert_eq!(api.get("/devices/ids?search=0.6").await, json!([2]));
    let csv = api.get("/devices/export?format=csv&search=0.1").await;
    assert!(
        csv.as_str()
            .unwrap()
            .contains(&format!("1,old,127.50.0.1,{port},"))
    );

    for (address, status, message) in [
        ("127.50.0.1", 409, "belongs to device \"old\""),
        ("127.50.0.7", 422, "not a device address"),
        ("127.51.0.1", 422, "not a device address"),
    ] {
        let device = json!({ "hostname": "x", "profile": "base", "address": address });
        let (actual, answer) = api.call("POST", "/devices", device).await;
        assert_eq!(actual, status, "{answer}");
        assert!(error(&answer).contains(message), "{answer}");
    }
    let mut bulk = bulk;
    bulk["count"] = json!(3);
    let (status, answer) = api.call("POST", "/devices/bulk", bulk).await;
    assert_eq!(status, 409, "only two are left");
    assert!(error(&answer).contains("no free addresses"), "{answer}");
    drop(api);

    // A new network in the configuration file gives everybody a new address.
    let port = free_port();
    let network = Addressing::Ip {
        network: "127.60.0.0/24".parse().unwrap(),
        port,
    };
    let api = Api::open_with(Store::open(path).await.unwrap(), network).await;
    assert_eq!(api.get("/devices/2").await["address"], "127.60.0.2");
}
