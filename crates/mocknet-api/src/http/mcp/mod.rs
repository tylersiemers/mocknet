//! The MCP server at `/mcp`: the REST API as tools for agents.
//!
//! Every tool is derived from the OpenAPI description and runs its request
//! through the same router, so the two cannot drift apart.

mod skill;
mod tools;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use axum::http::header::CONTENT_TYPE;
use rmcp::ErrorData;
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, GetSkillRequestParams,
    GetSkillResult, Implementation, ListResourcesResult, ListSkillsResult, ListToolsResult,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::error::RecvError;
use tower::ServiceExt;
use utoipa::openapi::OpenApi;

use crate::live::Live;
use skill::BundledSkill;
use tools::{ApiTool, WATCH_EVENTS};

const INSTRUCTIONS: &str = "MockNet simulates up to 10,000 network devices over SSH, with mock \
    output, to test inventory and discovery systems. These tools do everything its REST API does. \
    Start with list_devices and list_profiles. Use preview_device to see what a device answers, \
    list_unmatched_commands to find missing mock data, and add_command or replace_profile to add \
    it. export_profile returns a profile as YAML, a good example for a new one. The guide is the \
    resource skill://mocknet/SKILL.md.";

const DEFAULT_WATCH_SECONDS: u64 = 5;
const MAX_WATCH_SECONDS: u64 = 30;

/// Web pages may only call the server if they come from this computer.
/// Otherwise any site could, by pointing its own name at 127.0.0.1. Agents that
/// are not web pages send no origin.
const ORIGINS: [&str; 3] = ["http://localhost:*", "http://127.0.0.1:*", "http://[::1]:*"];

/// Serves MCP at `/mcp`. `api` answers the requests that `document` describes.
pub fn router(api: Router, document: &OpenApi, live: Arc<Live>) -> Router {
    let server = McpServer {
        api,
        live,
        tools: tools::from_openapi(document).into(),
        skill: Arc::new(BundledSkill::new()),
    };
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        // Containers reach the server by names that it cannot know. Web pages,
        // which this check is about, are stopped by their origin.
        .disable_allowed_hosts()
        .with_allowed_origins(ORIGINS);
    let sessions = Arc::new(NeverSessionManager::default());
    let service = StreamableHttpService::new(move || Ok(server.clone()), sessions, config);
    Router::new().route_service("/mcp", service)
}

#[derive(Clone)]
struct McpServer {
    api: Router,
    live: Arc<Live>,
    tools: Arc<[ApiTool]>,
    skill: Arc<BundledSkill>,
}

impl McpServer {
    /// Runs a tool. The error is for the agent to read.
    async fn run(&self, tool: &ApiTool, arguments: Map<String, Value>) -> Result<String, String> {
        tool.check(&arguments)?;
        if tool.name() == WATCH_EVENTS {
            return self.watch(&arguments).await;
        }
        let (uri, body) = tool.request(&arguments)?;
        let mut request = Request::builder().method(tool.method.clone()).uri(uri);
        if let Some((content_type, _)) = &body {
            request = request.header(CONTENT_TYPE, *content_type);
        }
        let body = body.map_or_else(Body::empty, |(_, text)| Body::from(text));
        let request = request.body(body).map_err(|e| e.to_string())?;
        // The router's error type has no values.
        let Ok(response) = self.api.clone().oneshot(request).await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await;
        let text = String::from_utf8_lossy(&bytes.map_err(|e| e.to_string())?).into_owned();
        if status.is_success() {
            return Ok(if text.is_empty() {
                "Done.".into()
            } else {
                text
            });
        }
        let answer: Value = serde_json::from_str(&text).unwrap_or_default();
        Err(answer["error"].as_str().map_or(text, str::to_owned))
    }

    /// Tool calls have one answer, so this collects events for a while.
    async fn watch(&self, arguments: &Map<String, Value>) -> Result<String, String> {
        let seconds = match arguments.get("seconds") {
            None | Some(Value::Null) => DEFAULT_WATCH_SECONDS,
            Some(value) => value
                .as_u64()
                .filter(|seconds| (1..=MAX_WATCH_SECONDS).contains(seconds))
                .ok_or(format!("seconds must be from 1 to {MAX_WATCH_SECONDS}"))?,
        };
        let mut receiver = self.live.subscribe();
        let mut updates = Vec::new();
        let collect = async {
            loop {
                match receiver.recv().await {
                    Ok(update) => updates.push(update),
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        };
        // Running out of time is how this ends.
        let _ = tokio::time::timeout(Duration::from_secs(seconds), collect).await;
        let updates: Vec<_> = updates.iter().map(AsRef::as_ref).collect();
        serde_json::to_string(&updates).map_err(|e| e.to_string())
    }
}

/// The arguments of the one tool that is not a plain request.
fn watch_schema() -> Value {
    json!({
        "seconds": {
            "type": "integer",
            "minimum": 1,
            "maximum": MAX_WATCH_SECONDS,
            "default": DEFAULT_WATCH_SECONDS,
            "description": "How long to watch before answering, with one update a second.",
        }
    })
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_skills()
            .build();
        ServerConfig::new(capabilities)
            .with_server_info(Implementation::new("mocknet", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = self.tools.iter().map(|tool| tool.tool.clone());
        Ok(ListToolsResult::with_all_items(tools.collect()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let tool = self.tools.iter().find(|tool| tool.name() == request.name);
        let tool = tool.ok_or_else(|| {
            ErrorData::invalid_params(format!("there is no tool named {:?}", request.name), None)
        })?;
        let arguments = request.arguments.unwrap_or_default();
        let result = match self.run(tool, arguments).await {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
        };
        Ok(result.into())
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(self.skill.resources()))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let contents = self.skill.read(&request.uri).ok_or_else(|| {
            ErrorData::resource_not_found(format!("there is no resource {}", request.uri), None)
        })?;
        Ok(ReadResourceResult::new(vec![contents]).into())
    }

    async fn list_skills(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, ErrorData> {
        Ok(ListSkillsResult::with_all_items(vec![self.skill.entry()]))
    }

    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, ErrorData> {
        if request.uri != skill::URI {
            let message = format!("there is no skill {}", request.uri);
            return Err(ErrorData::invalid_params(message, None));
        }
        Ok(GetSkillResult::new(self.skill.entry()))
    }
}
