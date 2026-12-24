//! The MCP server, spoken to over HTTP as clients do.

use std::collections::BTreeSet;

use super::*;

const VERSION: &str = "2026-07-28";

fn message(method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": VERSION,
        "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
}

impl Api {
    /// Sends a request, with an `Origin` as web pages do, and returns the whole
    /// answer.
    async fn mcp_from(&self, origin: Option<&str>, method: &str, params: Value) -> (u16, Value) {
        let name = params["name"].as_str().or(params["uri"].as_str());
        let mut request = Request::post("/mcp")
            .header("host", "mocknet:8080")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", VERSION)
            .header("mcp-method", method);
        if let Some(name) = name {
            request = request.header("mcp-name", name);
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        let body = Body::from(message(method, params).to_string());
        let (status, text) = self.send(request.body(body).unwrap()).await;
        let answer = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status.as_u16(), answer)
    }

    async fn mcp(&self, method: &str, params: Value) -> Value {
        let (status, answer) = self.mcp_from(None, method, params).await;
        assert_eq!(status, 200, "{answer}");
        answer["result"].clone()
    }

    /// Calls a tool, and returns its text or its error.
    async fn tool(&self, name: &str, arguments: Value) -> Result<String, String> {
        let params = json!({ "name": name, "arguments": arguments });
        let result = self.mcp("tools/call", params).await;
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }

    async fn tools(&self) -> Vec<Value> {
        let result = self.mcp("tools/list", json!({})).await;
        result["tools"].as_array().unwrap().clone()
    }
}

/// Calls every tool once and compares what was called with the API.
#[tokio::test]
async fn every_api_operation_is_a_tool_that_works() {
    let api = Api::new().await;
    let draft = BASE.replace("name: base", "name: draft");
    let edited = draft.replace("version 1", "version 2");
    let command = |text: &str| json!({ "match": text, "output": "hello {{ hostname }}" });
    let slow = json!({ "delay": { "min_ms": 1, "max_ms": 2 } });
    let calls = [
        ("read_addressing", json!({}), "\"port\""),
        ("create_profile", json!({ "yaml": draft }), "\"draft\""),
        (
            "replace_profile",
            json!({ "name": "draft", "yaml": edited }),
            "version 2",
        ),
        ("read_profile", json!({ "name": "draft" }), "version 2"),
        (
            "export_profile",
            json!({ "name": "draft" }),
            "# A comment to keep.",
        ),
        (
            "preview_profile",
            json!({ "yaml": draft, "command": "show color" }),
            "red",
        ),
        ("list_profiles", json!({}), "\"child\""),
        ("delete_profile", json!({ "name": "draft" }), "Done."),
        ("list_built_in_profiles", json!({}), "\"unchanged\""),
        (
            "restore_built_in_profile",
            json!({ "name": "base" }),
            "\"built_in\"",
        ),
        (
            "create_device",
            json!({ "hostname": "one", "profile": "base", "port": free_port(), "tags": ["b&c"] }),
            "\"id\":1",
        ),
        (
            "create_devices",
            json!({ "count": 4, "hostname": "n{n}", "profiles": { "base": 1 }, "first_id": 2 }),
            "\"created\":4",
        ),
        (
            "list_devices",
            json!({ "tag": "b&c", "limit": 5, "enabled": true }),
            "\"total\":1",
        ),
        (
            "list_device_ids",
            json!({ "search": "n", "tag": null }),
            "[1,2,3,4,5]",
        ),
        (
            "export_devices",
            json!({ "format": "csv", "search": "n2" }),
            "2,n2,127.0.0.1",
        ),
        ("list_tags", json!({}), "b&c"),
        ("read_device", json!({ "id": 1 }), "\"one\""),
        (
            "update_device",
            json!({ "id": 1, "hostname": "uno" }),
            "\"uno\"",
        ),
        (
            "update_devices",
            json!({ "ids": [1, 2], "add_tags": ["x"] }),
            "\"updated\":2",
        ),
        (
            "add_command",
            {
                let mut arguments = command("show a");
                arguments["id"] = json!(1);
                arguments
            },
            "show a",
        ),
        (
            "replace_commands",
            json!({ "id": 1, "commands": [command("show b")] }),
            "show b",
        ),
        ("list_commands", json!({ "id": 1 }), "show b"),
        (
            "list_effective_commands",
            json!({ "id": 1 }),
            "show version",
        ),
        (
            "preview_device",
            json!({ "id": 1, "command": "sh b" }),
            "hello uno",
        ),
        ("read_device_activity", json!({ "id": 1 }), "[]"),
        (
            "create_fault_policy",
            json!({ "name": "slow lab", "tags": ["x"], "faults": slow }),
            "\"reaches\":2",
        ),
        (
            "replace_fault_policy",
            json!({ "name": "slow lab", "devices": [3], "faults": slow }),
            "\"reaches\":1",
        ),
        (
            "change_fault_policy_devices",
            json!({ "name": "slow lab", "add": [1, 4] }),
            "\"reaches\":3",
        ),
        (
            "read_fault_policy",
            json!({ "name": "slow lab" }),
            "\"max_ms\":2",
        ),
        ("list_fault_policies", json!({}), "slow lab"),
        ("read_injected_faults", json!({}), "connections_refused"),
        ("restart_faults", json!({}), "Done."),
        (
            "delete_fault_policy",
            json!({ "name": "slow lab" }),
            "Done.",
        ),
        ("list_top_commands", json!({ "limit": 3 }), "[]"),
        ("list_unmatched_commands", json!({}), "[]"),
        (
            "clear_unmatched_commands",
            json!({ "profile": "base", "command": "x" }),
            "Done.",
        ),
        (
            "watch_events",
            json!({ "seconds": 2 }),
            "\"sessions_active\":0",
        ),
        ("read_metrics", json!({}), "\"devices\":5"),
        ("read_metrics_history", json!({}), "\"devices\":5"),
        ("read_prometheus_metrics", json!({}), "mocknet_devices"),
        ("delete_device", json!({ "id": 1 }), "Done."),
        ("delete_devices", json!({ "ids": [2, 3] }), "\"deleted\":2"),
        (
            "delete_matching_devices",
            json!({ "search": "n4" }),
            "\"deleted\":1",
        ),
    ];
    let mut called = BTreeSet::new();
    for (name, arguments, expected) in calls {
        let answer = api.tool(name, arguments).await;
        let answer = answer.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(answer.contains(expected), "{name}: {answer}");
        called.insert(name.to_owned());
    }

    let tools = api.tools().await;
    let name = |tool: &Value| tool["name"].as_str().unwrap().to_owned();
    let listed: BTreeSet<String> = tools.iter().map(name).collect();
    let document = api.get("/openapi.json").await;
    let paths = document["paths"].as_object().unwrap().values();
    let operations = paths.flat_map(|path| path.as_object().unwrap().values());
    let in_api: BTreeSet<String> = operations
        .map(|operation| operation["operationId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, in_api);
    assert_eq!(called, in_api, "add a call for each new operation");
    assert_eq!(api.get("/devices/ids").await, json!([5]));
}

#[tokio::test]
async fn tools_describe_their_arguments_and_effects() {
    let api = Api::new().await;
    let tools = api.tools().await;
    let tool = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
    for tool in &tools {
        assert!(!tool["description"].as_str().unwrap().is_empty(), "{tool}");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert!(!schema.to_string().contains("$ref"), "{tool}");
        let properties = schema["properties"].as_object().unwrap();
        for name in schema["required"].as_array().unwrap() {
            assert!(properties.contains_key(name.as_str().unwrap()), "{tool}");
        }
    }
    let schema = &tool("create_device")["inputSchema"];
    assert_eq!(schema["required"], json!(["hostname", "profile"]));
    let schema = &tool("replace_fault_policy")["inputSchema"];
    assert_eq!(schema["required"], json!(["name", "faults"]), "once");
    let delay = &schema["properties"]["faults"]["properties"]["delay"];
    assert!(delay.to_string().contains("max_ms"), "{delay}");
    for (name, read_only, destructive) in [
        ("list_devices", true, false),
        ("preview_profile", true, false),
        ("create_devices", false, false),
        ("delete_devices", false, true),
        ("replace_profile", false, true),
        ("restore_built_in_profile", false, true),
    ] {
        let hints = &tool(name)["annotations"];
        assert_eq!(hints["readOnlyHint"], read_only, "{name}");
        assert_eq!(hints["destructiveHint"], destructive, "{name}");
    }
}

#[tokio::test]
async fn mistakes_in_a_call_are_explained_and_change_nothing() {
    let api = Api::new().await;
    api.device(json!({ "hostname": "one", "profile": "base", "port": free_port() }))
        .await;
    for (name, arguments, message) in [
        ("read_device", json!({ "id": 9 }), "no device with ID 9"),
        ("read_device", json!({}), "\"id\" is missing"),
        ("read_device", json!({ "id": [1] }), "single value"),
        // Neither may reach another address of the API.
        (
            "read_profile",
            json!({ "name": "../devices" }),
            "../devices",
        ),
        (
            "read_profile",
            json!({ "name": "base/yaml?x" }),
            "base/yaml?x",
        ),
        (
            "list_devices",
            json!({ "tags": "lab" }),
            "no argument \"tags\"",
        ),
        ("delete_matching_devices", json!({}), "name a condition"),
        ("create_device", json!({ "hostname": "two" }), "profile"),
        ("create_profile", json!({ "yaml": "name: x" }), "x"),
        (
            "replace_commands",
            json!({ "id": 1 }),
            "\"commands\" is missing",
        ),
        ("watch_events", json!({ "seconds": 31 }), "from 1 to 30"),
    ] {
        let error = api.tool(name, arguments).await.unwrap_err();
        assert!(error.contains(message), "{name}: {error}");
    }
    let params = json!({ "name": "nothing", "arguments": {} });
    let (_, answer) = api.mcp_from(None, "tools/call", params).await;
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
    assert_eq!(api.get("/devices/ids").await, json!([1]));
}

#[tokio::test]
async fn the_guide_is_served_as_a_skill() {
    let api = Api::new().await;
    let server = api.mcp("server/discover", json!({})).await;
    let extensions = &server["capabilities"]["extensions"];
    assert!(
        extensions["io.modelcontextprotocol/skills"].is_object(),
        "{server}"
    );
    let skills = api.mcp("skills/list", json!({})).await;
    let skill = &skills["skills"][0];
    assert_eq!(skill["frontmatter"]["name"], "mocknet");
    let same = api.mcp("skills/get", json!({ "uri": skill["uri"] })).await;
    assert_eq!(same["skill"], *skill);

    let resources = api.mcp("resources/list", json!({})).await;
    let files = skill["resources"].as_array().unwrap();
    assert_eq!(
        resources["resources"].as_array().unwrap().len(),
        files.len()
    );
    for file in files {
        let result = api
            .mcp("resources/read", json!({ "uri": file["uri"] }))
            .await;
        let text = result["contents"][0]["text"].as_str().unwrap();
        assert_eq!(file["size"], text.len());
    }
    for method in ["skills/get", "resources/read"] {
        let params = json!({ "uri": "skill://mocknet/../secret" });
        let (_, answer) = api.mcp_from(None, method, params).await;
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
    }
}

#[tokio::test]
async fn web_pages_from_elsewhere_cannot_call_tools() {
    let api = Api::new().await;
    let call = async |origin| {
        let answer = api.mcp_from(Some(origin), "tools/list", json!({}));
        answer.await.0
    };
    assert_eq!(call("http://example.com:8080").await, 403);
    assert_eq!(call("null").await, 403);
    assert_eq!(call("http://localhost:3000").await, 200);
}
