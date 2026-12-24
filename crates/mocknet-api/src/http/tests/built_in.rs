//! Built-in profiles across releases: each test restarts with other ones.

use super::*;
use crate::store::StoredProfile;

const MINE: &str = "  - { match: show mine, output: mine }\n";
const NEW: &str = "  - { match: show new, output: \"new on {{ hostname }}\" }\n";

struct Database {
    _folder: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Database {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mocknet.db");
        Self {
            _folder: folder,
            path,
        }
    }

    async fn store(&self) -> Store {
        Store::open(&self.path).await.unwrap()
    }

    /// Starts MockNet with the built-in profiles of a release.
    async fn start(&self, built_in: &[&str]) -> Api {
        Api::release(self.store().await, built_in).await
    }

    async fn profile(&self, name: &str) -> StoredProfile {
        let contents = self.store().await.load().await.unwrap().unwrap();
        let mut profiles = contents.profiles.into_iter();
        profiles.find(|profile| profile.name == name).unwrap()
    }
}

/// Each built-in profile with its state, and whether its update was skipped.
async fn states(api: &Api) -> Value {
    let list = api.get("/built-in-profiles").await;
    let line = |p: &Value| json!([p["name"], p["state"], p["update_skipped"]]);
    list.as_array().unwrap().iter().map(line).collect()
}

async fn exported(api: &Api, name: &str) -> String {
    let path = format!("/api/v1/profiles/{name}/yaml");
    let (status, yaml) = api
        .send(Request::get(path).body(Body::empty()).unwrap())
        .await;
    assert_eq!(status, 200, "{yaml}");
    yaml
}

#[tokio::test]
async fn updates_reach_devices_and_keep_the_users_changes() {
    let database = Database::new();
    let api = database.start(&[BASE, CHILD]).await;
    let device = json!({ "hostname": "one", "profile": "child", "enabled": false });
    let serial = api.device(device).await["values"]["serial"].clone();
    let own = CHILD.replace("name: child", "name: own");
    assert_eq!(api.yaml("POST", "/profiles", &own).await.0, 201);
    assert_eq!(
        states(&api).await,
        json!([["base", "unchanged", false], ["child", "unchanged", false]])
    );
    // The same change as the release makes to another command, and a new one.
    let edited = BASE.replace("\"{{ color }}\"", "\"my {{ color }}\"") + MINE;
    assert_eq!(api.yaml("PUT", "/profiles/base", &edited).await.0, 200);
    assert_eq!(api.get("/profiles/base").await["origin"], "edited");
    drop(api);

    let base = BASE.replace("version 1", "version 2") + NEW;
    let child = CHILD.replace("ChildOS", "ChildOS 2");
    let added = "{ name: added, extends: base }";
    let api = database.start(&[&base, &child, added]).await;
    assert!(api.output(1, "show version").await.starts_with("version 2"));
    assert_eq!(api.output(1, "show new").await, "new on one\n");
    assert_eq!(api.output(1, "show color").await, "my red\n");
    assert_eq!(api.output(1, "show mine").await, "mine\n");
    let device = api.get("/devices/1").await;
    assert_eq!(device["os"], "ChildOS 2");
    assert_eq!(device["values"]["serial"], serial);
    let origins: Vec<Value> = api.get("/profiles").await.as_array().unwrap().clone();
    let origins: Value = origins.iter().map(|p| p["origin"].clone()).collect();
    assert_eq!(origins, json!(["built_in", "edited", "built_in", "own"]));
    drop(api);

    let api = database.start(&[&base, &child, added]).await;
    assert_eq!(api.output(1, "show mine").await, "mine\n");
    let (status, profile) = api
        .call("POST", "/built-in-profiles/base/restore", Value::Null)
        .await;
    assert_eq!((status, &profile["origin"]), (200, &json!("built_in")));
    assert_eq!(api.output(1, "show color").await, "red\n");
    assert_eq!(exported(&api, "base").await, base);
}

#[tokio::test]
async fn deleted_profiles_stay_away_and_own_ones_are_left_alone() {
    let database = Database::new();
    let api = database.start(&[BASE, CHILD]).await;
    api.call("DELETE", "/profiles/child", Value::Null).await;
    let own = "{ name: later, extends: base, os: Mine }";
    assert_eq!(api.yaml("POST", "/profiles", own).await.0, 201);
    drop(api);

    let later = "{ name: later, extends: base, os: Theirs }";
    let changed = CHILD.replace("ChildOS", "ChildOS 2");
    let api = database.start(&[BASE, &changed, later]).await;
    assert_eq!(
        states(&api).await,
        json!([
            ["base", "unchanged", false],
            ["child", "missing", false],
            ["later", "replaced", false]
        ])
    );
    assert_eq!(exported(&api, "later").await, own);
    let restore = async |name: &str| {
        let path = format!("/built-in-profiles/{name}/restore");
        api.call("POST", &path, Value::Null).await.0
    };
    assert_eq!(restore("child").await, 200);
    assert_eq!(restore("nobody").await, 404);
    drop(api);

    let changed = CHILD.replace("ChildOS", "ChildOS 3");
    let api = database.start(&[BASE, &changed, later]).await;
    assert_eq!(exported(&api, "child").await, changed, "updated again");

    // Profiles that a release no longer has stay, too.
    drop(api);
    let api = database.start(&[]).await;
    assert_eq!(api.get("/profiles").await.as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn an_update_that_would_break_something_is_skipped_alone() {
    let database = Database::new();
    let other = |version: u8| {
        let yaml = BASE.replace("name: base", "name: other");
        let yaml = yaml.replace("S######", "T######");
        yaml.replace("version 1", &format!("version {version}"))
    };
    let api = database.start(&[BASE, CHILD, &other(1)]).await;
    // This device needs a variable that the next release removes.
    let command = json!({ "match": "x", "output": "{{ color }}" });
    api.device(json!({
        "hostname": "one", "profile": "child", "enabled": false, "commands": [command]
    }))
    .await;
    drop(api);

    let without_color = BASE
        .replace("color: red, ", "")
        .replace("{{ color }}", "none");
    let child = CHILD.replace("ChildOS", "ChildOS 2");
    let release = [without_color.as_str(), &child, &other(2)];
    let api = database.start(&release).await;
    assert_eq!(api.output(1, "x").await, "red\n");
    assert_eq!(api.output(1, "show color").await, "red\n");
    assert_eq!(
        states(&api).await,
        json!([
            ["base", "unchanged", true],
            ["child", "unchanged", false],
            ["other", "unchanged", false]
        ])
    );
    let (status, answer) = api
        .call("POST", "/built-in-profiles/base/restore", Value::Null)
        .await;
    assert_eq!(status, 422);
    assert!(error(&answer).contains("color"), "{answer}");

    // Once nothing is in the way, the next start brings the update.
    let change = json!({ "commands": [] });
    assert_eq!(api.call("PATCH", "/devices/1", change).await.0, 200);
    drop(api);
    let api = database.start(&release).await;
    assert_eq!(api.output(1, "show color").await, "none\n");
}

/// A built-in profile as it is in this repository.
fn repository(name: &str) -> String {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations/earlier-profiles");
    std::fs::read_to_string(format!("{folder}/{name}.yaml")).unwrap()
}

#[tokio::test]
async fn databases_from_before_updates_are_upgraded() {
    let [cisco, nokia, mynewos] = ["cisco-ios", "nokia-sros", "mynewos"].map(repository);
    let without_ansible = |yaml: &str| -> String {
        let lines = yaml.split_inclusive('\n');
        let lines = lines.filter(|line| !line.starts_with("ansible_network_os"));
        lines.collect()
    };
    let old_notice = |yaml: &str| {
        yaml.replace(" MockData.", " Nokia.").replace(
            "All rights reserved. This is simulated output.",
            "All rights reserved. Some older words.",
        )
    };
    // As the first release had it, with a command of the user.
    let edited = without_ansible(&old_notice(&nokia)) + MINE;
    let untouched = without_ansible(&cisco);
    let unrelated = BASE.replace("name: base", "name: mynewos");

    let database = Database::new();
    let api = database
        .start(&[&untouched, &edited, &unrelated, BASE])
        .await;
    drop(api);
    database.store().await.forget_bases().await;

    let new_cisco = format!("{cisco}{NEW}");
    let new_nokia = format!("{nokia}{NEW}");
    let edge = repository("mynewos-edge");
    let release = [new_cisco.as_str(), &new_nokia, &mynewos, &edge];
    let api = database.start(&release).await;
    assert_eq!(
        states(&api).await,
        json!([
            ["cisco-ios", "unchanged", false],
            ["mynewos", "replaced", false],
            ["mynewos-edge", "missing", false],
            ["nokia-sros", "edited", false]
        ])
    );
    let yaml = exported(&api, "nokia-sros").await;
    for part in ["show mine", "show new", "MockData", "nokia.sros.md"] {
        assert!(yaml.contains(part), "{part}: {yaml}");
    }
    assert!(!yaml.contains("older words"));
    assert_eq!(exported(&api, "mynewos").await, unrelated);
    assert_eq!(exported(&api, "base").await, BASE);
    drop(api);

    assert_eq!(database.profile("cisco-ios").await.yaml, new_cisco);
    assert_eq!(database.profile("base").await.base, None);
    let api = database.start(&release).await;
    assert_eq!(states(&api).await[2][1], "missing", "still deleted");
}
