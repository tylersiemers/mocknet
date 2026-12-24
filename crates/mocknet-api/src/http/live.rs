//! Live metrics, command statistics and Prometheus.

use std::fmt::Write;

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use serde::Deserialize;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::{Stream, StreamExt};
use utoipa::IntoParams;

use super::ApiState;
use super::error::Query;
use crate::activity::{BUCKETS, CommandCount};
use crate::live::{Metrics, Update};

const DEFAULT_LIMIT: usize = 20;

/// Watch metrics and sessions as Server-Sent Events.
///
/// There is one event a second, named `update`. It lists at most 50 session
/// events, however many there were.
#[utoipa::path(get, path = "/events", tag = "live",
    responses((status = 200, content_type = "text/event-stream",
        description = "The data of each event", body = Update)))]
pub async fn events(
    State(state): State<ApiState>,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    let updates = BroadcastStream::new(state.live.subscribe());
    // A client that falls behind misses updates rather than growing a queue.
    let updates = updates.filter_map(Result::ok);
    let events = updates.map(|update| Event::default().event("update").json_data(update.as_ref()));
    Sse::new(events).keep_alive(KeepAlive::default())
}

/// The load over the last second, as in the latest live event.
#[utoipa::path(get, path = "/metrics", tag = "live",
    responses((status = 200, body = Metrics)))]
pub async fn current(State(state): State<ApiState>) -> Json<Metrics> {
    Json(state.live.latest().metrics.clone())
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CommandsRequest {
    /// At most 1000. The default is 20.
    limit: Option<usize>,
}

/// List the most-used commands since the server started.
#[utoipa::path(get, path = "/commands/top", tag = "live",
    params(CommandsRequest),
    responses((status = 200, body = Vec<CommandCount>)))]
pub async fn top_commands(
    State(state): State<ApiState>,
    Query(request): Query<CommandsRequest>,
) -> Json<Vec<CommandCount>> {
    let limit = request.limit.unwrap_or(DEFAULT_LIMIT);
    Json(state.activity.top_commands(limit))
}

/// List the commands that got the unknown-command error: missing mock data.
#[utoipa::path(get, path = "/commands/unmatched", tag = "live",
    params(CommandsRequest),
    responses((status = 200, body = Vec<CommandCount>)))]
pub async fn unmatched_commands(
    State(state): State<ApiState>,
    Query(request): Query<CommandsRequest>,
) -> Json<Vec<CommandCount>> {
    let limit = request.limit.unwrap_or(DEFAULT_LIMIT);
    Json(state.activity.unmatched_commands(limit))
}

/// Forget the unmatched commands, for example after adding the missing data.
#[utoipa::path(delete, path = "/commands/unmatched", tag = "live",
    responses((status = 204)))]
pub async fn clear_unmatched_commands(State(state): State<ApiState>) -> StatusCode {
    state.activity.clear_unmatched_commands();
    StatusCode::NO_CONTENT
}

/// Metrics for Prometheus.
#[utoipa::path(get, path = "/metrics", tag = "live",
    responses((status = 200, body = String, content_type = "text/plain")))]
pub async fn prometheus(State(state): State<ApiState>) -> impl IntoResponse {
    let content_type = "text/plain; version=0.0.4; charset=utf-8";
    ([(header::CONTENT_TYPE, content_type)], exposition(&state))
}

fn exposition(state: &ApiState) -> String {
    let totals = state.activity.totals();
    let devices = state.fleet.devices();
    let enabled = devices.iter().filter(|entry| entry.record.enabled).count();

    let mut text = String::new();
    let mut metric = |name: &str, kind: &str, help: &str, samples: &[(&str, String)]| {
        // Writing to a string cannot fail.
        let _ = writeln!(text, "# HELP mocknet_{name} {help}");
        let _ = writeln!(text, "# TYPE mocknet_{name} {kind}");
        for (suffix, value) in samples {
            let _ = writeln!(text, "mocknet_{name}{suffix} {value}");
        }
    };
    metric(
        "devices",
        "gauge",
        "Simulated devices.",
        &[
            ("{enabled=\"true\"}", enabled.to_string()),
            ("{enabled=\"false\"}", (devices.len() - enabled).to_string()),
        ],
    );
    metric(
        "connections_open",
        "gauge",
        "Open TCP connections to devices.",
        &[("", totals.connections_open.to_string())],
    );
    metric(
        "sessions_active",
        "gauge",
        "Connections that are logged in.",
        &[("", totals.sessions_active.to_string())],
    );
    metric(
        "connections_total",
        "counter",
        "TCP connections accepted.",
        &[("", totals.connections.to_string())],
    );
    metric(
        "logins_total",
        "counter",
        "Login attempts.",
        &[
            ("{result=\"accepted\"}", totals.logins.to_string()),
            ("{result=\"rejected\"}", totals.login_failures.to_string()),
        ],
    );
    metric(
        "commands_total",
        "counter",
        "Commands received.",
        &[("", totals.commands.to_string())],
    );
    metric(
        "commands_unmatched_total",
        "counter",
        "Commands that got the unknown-command error.",
        &[("", totals.unmatched.to_string())],
    );
    let mut cumulative = 0;
    let limits = BUCKETS.iter().map(f64::to_string);
    let mut samples: Vec<(String, String)> = limits
        .chain(["+Inf".to_owned()])
        .zip(totals.response_times)
        .map(|(limit, count)| {
            cumulative += count;
            (format!("_bucket{{le=\"{limit}\"}}"), cumulative.to_string())
        })
        .collect();
    samples.push(("_sum".into(), totals.response_seconds.to_string()));
    samples.push(("_count".into(), cumulative.to_string()));
    let samples: Vec<_> = samples
        .iter()
        .map(|(suffix, value)| (suffix.as_str(), value.clone()))
        .collect();
    metric(
        "command_duration_seconds",
        "histogram",
        "Time from reading a command until its answer was handed to the connection.",
        &samples,
    );
    text
}
