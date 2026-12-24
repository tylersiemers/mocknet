//! Turns the OpenAPI description into MCP tools, and tool calls into requests.

use std::sync::Arc;

use axum::http::Method;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{Map, Value, json};
use utoipa::openapi::OpenApi;

/// Streams without end, so it is not run as a plain request.
pub const WATCH_EVENTS: &str = "watch_events";

const JSON: &str = "application/json";
const YAML: &str = "application/yaml";

/// A content type, and a request body of that type.
type Content = (&'static str, String);

/// Where the request body comes from.
enum Body {
    None,
    /// Each field of the JSON object is an argument.
    Fields(Vec<String>),
    /// The JSON value is one argument.
    Whole(String),
    /// The text is the argument `yaml`. JSON is YAML too, so this leaves
    /// nothing out.
    Yaml,
}

/// An API operation as a tool. The tool's name is the operation's ID.
pub struct ApiTool {
    pub tool: Tool,
    pub method: Method,
    path: String,
    /// The names of the query parameters.
    query: Vec<String>,
    /// The names of the parameters in the path.
    in_path: Vec<String>,
    body: Body,
}

/// One tool for each operation, always in the same order.
pub fn from_openapi(document: &OpenApi) -> Vec<ApiTool> {
    let document = serde_json::to_value(document).unwrap_or_default();
    let schemas = &document["components"]["schemas"];
    let mut tools = Vec::new();
    for (path, operations) in document["paths"].as_object().into_iter().flatten() {
        for (method, operation) in operations.as_object().into_iter().flatten() {
            if let Ok(method) = Method::from_bytes(method.to_uppercase().as_bytes()) {
                tools.push(tool(path, method, operation, schemas));
            }
        }
    }
    tools
}

fn tool(path: &str, method: Method, operation: &Value, schemas: &Value) -> ApiTool {
    let name = operation["operationId"].as_str().unwrap_or_default();
    let mut properties = Map::new();
    let mut required = Vec::new();
    let (mut query, mut in_path) = (Vec::new(), Vec::new());
    for parameter in operation["parameters"].as_array().into_iter().flatten() {
        let name = parameter["name"].as_str().unwrap_or_default().to_owned();
        let mut schema = inline(&parameter["schema"], schemas);
        if let Some(description) = parameter.get("description") {
            schema["description"] = description.clone();
        }
        properties.insert(name.clone(), schema);
        if parameter["required"] == true {
            required.push(name.clone());
        }
        match parameter["in"].as_str() {
            Some("path") => in_path.push(name),
            _ => query.push(name),
        }
    }

    let content = &operation["requestBody"]["content"];
    let schema = inline(&content[JSON]["schema"], schemas);
    let body = if content[YAML].is_object() {
        required.push("yaml".into());
        let description = "The whole profile as YAML. export_profile shows examples, and \
            skill://mocknet/docs/profiles.md explains the format.";
        let schema = json!({ "type": "string", "description": description });
        properties.insert("yaml".into(), schema);
        Body::Yaml
    } else if let Some(fields) = schema["properties"].as_object() {
        let names = schema["required"].as_array().into_iter().flatten();
        for name in names.filter_map(Value::as_str) {
            // A name in both the path and the body is one argument.
            if !required.iter().any(|other| other == name) {
                required.push(name.to_owned());
            }
        }
        properties.extend(fields.clone());
        Body::Fields(fields.keys().cloned().collect())
    } else if content[JSON].is_object() {
        // Named after what it replaces, such as `/devices/{id}/commands`.
        let name = path.rsplit('/').next().unwrap_or_default().to_owned();
        required.push(name.clone());
        properties.insert(name.clone(), schema);
        Body::Whole(name)
    } else {
        Body::None
    };
    if name == WATCH_EVENTS
        && let Value::Object(own) = super::watch_schema()
    {
        properties = own;
    }

    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), properties.into());
    schema.insert("required".into(), required.into());
    schema.insert("additionalProperties".into(), false.into());
    let tool = Tool::new(name.to_owned(), describe(name, operation), Arc::new(schema));
    ApiTool {
        tool: tool.with_annotations(annotations(&method, path)),
        method,
        path: path.to_owned(),
        query,
        in_path,
        body,
    }
}

/// The API's own description, and what differs for a tool.
fn describe(name: &str, operation: &Value) -> String {
    let texts = [&operation["summary"], &operation["description"]];
    let mut texts: Vec<&str> = texts.into_iter().filter_map(Value::as_str).collect();
    match name {
        WATCH_EVENTS => {
            texts = vec![
                "Watch metrics and sessions for some seconds, then return one update for each \
                 second. An update lists at most 50 session events, however many there were.",
            ];
        }
        "export_devices" => texts.push(
            "The answer grows with the number of devices. To save a large export to a file, \
             download /api/v1/devices/export over HTTP instead, with the same arguments.",
        ),
        _ => {}
    }
    texts.join("\n\n")
}

/// Tells clients which calls to ask the user about.
fn annotations(method: &Method, path: &str) -> ToolAnnotations {
    let read_only = *method == Method::GET || path.ends_with("/preview");
    // Everything else sent with POST only adds something.
    let destroys = ["/delete", "/restore"]
        .iter()
        .any(|end| path.ends_with(end));
    let destructive = !read_only && (*method != Method::POST || destroys);
    ToolAnnotations::new()
        .read_only(read_only)
        .destructive(destructive)
        .idempotent(read_only || *method == Method::PUT || *method == Method::DELETE)
        .open_world(false)
}

/// Replaces references by what they refer to, because not every client can
/// follow them. No request body contains itself.
fn inline(schema: &Value, schemas: &Value) -> Value {
    match schema {
        Value::Object(fields) => {
            let reference = fields.get("$ref").and_then(Value::as_str);
            let name = reference.and_then(|path| path.rsplit('/').next());
            let mut result = match name {
                Some(name) => match inline(&schemas[name], schemas) {
                    Value::Object(target) => target,
                    _ => Map::new(),
                },
                None => Map::new(),
            };
            for (key, value) in fields.iter().filter(|(key, _)| *key != "$ref") {
                result.insert(key.clone(), inline(value, schemas));
            }
            Value::Object(result)
        }
        Value::Array(items) => items.iter().map(|item| inline(item, schemas)).collect(),
        other => other.clone(),
    }
}

impl ApiTool {
    pub fn name(&self) -> &str {
        &self.tool.name
    }

    /// Refuses arguments that the tool does not have. The API ignores unknown
    /// query parameters, but an agent should learn that a filter did nothing.
    pub fn check(&self, arguments: &Map<String, Value>) -> Result<(), String> {
        let properties = self.tool.input_schema.get("properties");
        let known = properties.and_then(Value::as_object);
        let is_known = |name: &String| known.is_some_and(|known| known.contains_key(name));
        match arguments.keys().find(|name| !is_known(name)) {
            Some(name) => Err(format!("{} has no argument {name:?}", self.name())),
            None => Ok(()),
        }
    }

    /// The address and the body.
    pub fn request(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<(String, Option<Content>), String> {
        let missing = |name: &str| format!("the argument {name:?} is missing");
        let mut uri = self.path.clone();
        for name in &self.in_path {
            let value = text(arguments, name)?.ok_or_else(|| missing(name))?;
            uri = uri.replace(&format!("{{{name}}}"), &encode(&value));
        }
        let mut separator = '?';
        for name in &self.query {
            if let Some(value) = text(arguments, name)? {
                uri.push(separator);
                uri.push_str(&format!("{name}={}", encode(&value)));
                separator = '&';
            }
        }
        let body = match &self.body {
            Body::None => None,
            Body::Fields(names) => {
                let given = arguments.iter().filter(|(name, _)| names.contains(name));
                let fields: Map<_, _> = given.map(|(k, v)| (k.clone(), v.clone())).collect();
                Some((JSON, Value::Object(fields).to_string()))
            }
            Body::Whole(name) => {
                let value = arguments.get(name).ok_or_else(|| missing(name))?;
                Some((JSON, value.to_string()))
            }
            Body::Yaml => {
                let yaml = text(arguments, "yaml")?.ok_or_else(|| missing("yaml"))?;
                Some((YAML, yaml))
            }
        };
        Ok((uri, body))
    }
}

fn encode(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

/// An argument that is not JSON in the request.
fn text(arguments: &Map<String, Value>, name: &str) -> Result<Option<String>, String> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(value @ (Value::Number(_) | Value::Bool(_))) => Ok(Some(value.to_string())),
        Some(_) => Err(format!("the argument {name:?} must be a single value")),
    }
}
