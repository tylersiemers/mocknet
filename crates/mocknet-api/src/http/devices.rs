//! Devices, their custom commands, and previews.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use mocknet_core::{CommandSource, LiveDevice, Origin, Session, Step};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::ApiState;
use super::error::{ApiError, ErrorBody, JsonBody, Path, Query};
use crate::fleet::DeviceEntry;
use crate::model::{BulkDevices, Credentials, DeviceUpdate, NewDevice};

const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 1000;

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceSummary {
    id: u32,
    hostname: String,
    /// IP address to connect to.
    address: String,
    port: u16,
    profile: String,
    vendor: String,
    os: String,
    enabled: bool,
    credentials: Credentials,
    tags: BTreeSet<String>,
    /// How many custom commands the device has.
    custom_commands: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceDetail {
    #[serde(flatten)]
    summary: DeviceSummary,
    /// Variables set on this device.
    variables: BTreeMap<String, String>,
    /// Every variable that templates see, generated and inherited ones included.
    values: BTreeMap<String, String>,
    commands: Vec<CommandSource>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DevicePage {
    /// Devices that match, on all pages.
    total: usize,
    items: Vec<DeviceSummary>,
}

fn summary(state: &ApiState, entry: &DeviceEntry) -> DeviceSummary {
    let record = &entry.record;
    let device = entry.device();
    let profile = device.profile();
    DeviceSummary {
        id: record.id,
        hostname: record.hostname.clone(),
        address: state.address.to_string(),
        port: record.port,
        profile: record.profile.clone(),
        vendor: profile.vendor().to_owned(),
        os: profile.os().to_owned(),
        enabled: record.enabled,
        credentials: record.credentials.clone(),
        tags: record.tags.clone(),
        custom_commands: record.commands.len(),
    }
}

fn detail(state: &ApiState, entry: &DeviceEntry) -> Json<DeviceDetail> {
    Json(DeviceDetail {
        summary: summary(state, entry),
        variables: entry.record.variables.clone(),
        values: entry.device().all_variables(),
        commands: entry.record.commands.clone(),
    })
}

/// Which devices to act on. All given conditions must hold.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeviceFilter {
    /// Part of the hostname, a tag or the port.
    search: Option<String>,
    profile: Option<String>,
    tag: Option<String>,
    enabled: Option<bool>,
}

impl DeviceFilter {
    fn is_empty(&self) -> bool {
        let Self {
            search,
            profile,
            tag,
            enabled,
        } = self;
        // An empty search matches everything.
        search.as_ref().is_none_or(|text| text.trim().is_empty())
            && profile.is_none()
            && tag.is_none()
            && enabled.is_none()
    }

    pub fn apply(&self, state: &ApiState) -> Vec<Arc<DeviceEntry>> {
        let search = self.search.as_deref().unwrap_or_default();
        let search = search.trim().to_lowercase();
        let matches = |entry: &Arc<DeviceEntry>| {
            let device = &entry.record;
            let contains = |text: &str| text.to_lowercase().contains(&search);
            let found = search.is_empty()
                || contains(&device.hostname)
                || device.tags.iter().any(|tag| contains(tag))
                || device.port.to_string().contains(&search);
            found
                && self.profile.as_ref().is_none_or(|p| *p == device.profile)
                && self.tag.as_ref().is_none_or(|t| device.tags.contains(t))
                && self.enabled.is_none_or(|e| e == device.enabled)
        };
        let mut devices = state.fleet.devices();
        devices.retain(matches);
        devices
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    #[default]
    Id,
    Hostname,
    Port,
    Profile,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageRequest {
    #[param(inline)]
    sort: Option<Sort>,
    descending: Option<bool>,
    offset: Option<usize>,
    /// At most 1000. The default is 100.
    limit: Option<usize>,
}

/// List devices.
#[utoipa::path(get, path = "/devices", tag = "devices",
    params(DeviceFilter, PageRequest),
    responses((status = 200, body = DevicePage)))]
pub async fn list(
    State(state): State<ApiState>,
    Query(filter): Query<DeviceFilter>,
    Query(page): Query<PageRequest>,
) -> Json<DevicePage> {
    let mut devices = filter.apply(&state);
    // Devices arrive by ID, and sorting keeps that order among equals.
    match page.sort.unwrap_or_default() {
        Sort::Id => {}
        Sort::Hostname => devices.sort_by(|a, b| a.record.hostname.cmp(&b.record.hostname)),
        Sort::Port => devices.sort_by_key(|entry| entry.record.port),
        Sort::Profile => devices.sort_by(|a, b| a.record.profile.cmp(&b.record.profile)),
    }
    if page.descending.unwrap_or(false) {
        devices.reverse();
    }
    let limit = page.limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT);
    let items = devices.iter().skip(page.offset.unwrap_or(0)).take(limit);
    Json(DevicePage {
        total: devices.len(),
        items: items.map(|entry| summary(&state, entry)).collect(),
    })
}

/// Create one device.
#[utoipa::path(post, path = "/devices", tag = "devices",
    request_body = NewDevice,
    responses(
        (status = 201, body = DeviceDetail),
        (status = 409, description = "The ID, hostname or port is taken", body = ErrorBody),
        (status = 422, body = ErrorBody)))]
pub async fn create(
    State(state): State<ApiState>,
    JsonBody(device): JsonBody<NewDevice>,
) -> Result<(StatusCode, Json<DeviceDetail>), ApiError> {
    let created = state.fleet.create(vec![device], Vec::new()).await?;
    let id = created.first().map_or(0, |record| record.id);
    let entry = state.fleet.device(id)?;
    Ok((StatusCode::CREATED, detail(&state, &entry)))
}

/// Which devices were created.
#[derive(Debug, Serialize, ToSchema)]
pub struct BulkCreated {
    created: usize,
    first_id: u32,
    last_id: u32,
    first_port: u16,
    last_port: u16,
}

/// Create many similar devices: all of them, or none if one is not possible.
#[utoipa::path(post, path = "/devices/bulk", tag = "devices",
    request_body = BulkDevices,
    responses(
        (status = 201, body = BulkCreated),
        (status = 409, description = "An ID, hostname or port is taken, or the open file limit is too low", body = ErrorBody),
        (status = 422, body = ErrorBody)))]
pub async fn create_bulk(
    State(state): State<ApiState>,
    JsonBody(bulk): JsonBody<BulkDevices>,
) -> Result<(StatusCode, Json<BulkCreated>), ApiError> {
    let created = state.fleet.create(Vec::new(), vec![bulk]).await?;
    let (Some(first), Some(last)) = (created.first(), created.last()) else {
        return Err(ApiError::invalid("no devices were requested"));
    };
    let body = BulkCreated {
        created: created.len(),
        first_id: first.id,
        last_id: last.id,
        first_port: first.port,
        last_port: last.port,
    };
    Ok((StatusCode::CREATED, Json(body)))
}

/// Like [`DeviceFilter`], but refuses names it does not know: a misspelled
/// condition must not delete more than intended.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct DeleteRequest {
    /// Part of the hostname, a tag or the port.
    search: Option<String>,
    profile: Option<String>,
    tag: Option<String>,
    enabled: Option<bool>,
    /// Must be `true` to delete devices without any condition.
    all: Option<bool>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Deleted {
    deleted: usize,
}

/// Delete every device that matches.
#[utoipa::path(delete, path = "/devices", tag = "devices",
    params(DeleteRequest),
    responses(
        (status = 200, body = Deleted),
        (status = 422, description = "No condition was given", body = ErrorBody)))]
pub async fn delete_matching(
    State(state): State<ApiState>,
    Query(request): Query<DeleteRequest>,
) -> Result<Json<Deleted>, ApiError> {
    let filter = DeviceFilter {
        search: request.search,
        profile: request.profile,
        tag: request.tag,
        enabled: request.enabled,
    };
    if filter.is_empty() && request.all != Some(true) {
        return Err(ApiError::invalid(
            "name a condition, or pass all=true to delete every device",
        ));
    }
    let devices = filter.apply(&state);
    let ids: Vec<u32> = devices.iter().map(|entry| entry.record.id).collect();
    let deleted = ids.len();
    state.fleet.delete(ids).await?;
    Ok(Json(Deleted { deleted }))
}

/// Read a device.
#[utoipa::path(get, path = "/devices/{id}", tag = "devices",
    params(("id" = u32, Path)),
    responses((status = 200, body = DeviceDetail), (status = 404, body = ErrorBody)))]
pub async fn read(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
) -> Result<Json<DeviceDetail>, ApiError> {
    Ok(detail(&state, state.fleet.device(id)?.as_ref()))
}

/// Change a device. Open sessions stay and change with their next command.
#[utoipa::path(patch, path = "/devices/{id}", tag = "devices",
    params(("id" = u32, Path)),
    request_body = DeviceUpdate,
    responses(
        (status = 200, body = DeviceDetail),
        (status = 404, body = ErrorBody),
        (status = 409, description = "The hostname or port is taken", body = ErrorBody),
        (status = 422, body = ErrorBody)))]
pub async fn update(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
    JsonBody(update): JsonBody<DeviceUpdate>,
) -> Result<Json<DeviceDetail>, ApiError> {
    let entry = state.fleet.update(id, |_| update).await?;
    Ok(detail(&state, &entry))
}

/// Delete a device and drop its sessions.
#[utoipa::path(delete, path = "/devices/{id}", tag = "devices",
    params(("id" = u32, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn delete(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
) -> Result<StatusCode, ApiError> {
    state.fleet.delete(vec![id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// List the custom commands of a device.
#[utoipa::path(get, path = "/devices/{id}/commands", tag = "custom commands",
    params(("id" = u32, Path)),
    responses((status = 200, body = Vec<CommandSource>), (status = 404, body = ErrorBody)))]
pub async fn commands(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
) -> Result<Json<Vec<CommandSource>>, ApiError> {
    Ok(Json(state.fleet.device(id)?.record.commands.clone()))
}

/// Replace all custom commands of a device.
#[utoipa::path(put, path = "/devices/{id}/commands", tag = "custom commands",
    params(("id" = u32, Path)),
    request_body = Vec<CommandSource>,
    responses(
        (status = 200, body = Vec<CommandSource>),
        (status = 404, body = ErrorBody),
        (status = 422, description = "A command has a mistake", body = ErrorBody)))]
pub async fn replace_commands(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
    JsonBody(commands): JsonBody<Vec<CommandSource>>,
) -> Result<Json<Vec<CommandSource>>, ApiError> {
    let change = |_: &_| DeviceUpdate {
        commands: Some(commands),
        ..DeviceUpdate::default()
    };
    let entry = state.fleet.update(id, change).await?;
    Ok(Json(entry.record.commands.clone()))
}

/// Add one custom command to a device.
#[utoipa::path(post, path = "/devices/{id}/commands", tag = "custom commands",
    params(("id" = u32, Path)),
    request_body = CommandSource,
    responses(
        (status = 201, body = Vec<CommandSource>),
        (status = 404, body = ErrorBody),
        (status = 422, description = "The command has a mistake or already exists", body = ErrorBody)))]
pub async fn add_command(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
    JsonBody(command): JsonBody<CommandSource>,
) -> Result<(StatusCode, Json<Vec<CommandSource>>), ApiError> {
    let change = |device: &crate::model::DeviceRecord| {
        let mut commands = device.commands.clone();
        commands.push(command);
        DeviceUpdate {
            commands: Some(commands),
            ..DeviceUpdate::default()
        }
    };
    let entry = state.fleet.update(id, change).await?;
    Ok((StatusCode::CREATED, Json(entry.record.commands.clone())))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    command: String,
    /// By default the mode after login.
    mode: Option<String>,
    /// By default `admin`.
    username: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// The line was empty.
    Empty,
    /// A custom command of the device.
    Device,
    /// The device's profile or one of its parents.
    Profile,
    /// A mode change, paging control or logout.
    BuiltIn,
    /// The profile's unknown-command error.
    Unknown,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Preview {
    /// The prompt that the command was typed at.
    prompt: String,
    /// Exactly what a client would see, except that SSH ends lines with CRLF.
    output: String,
    level: Level,
    /// The profile that defines the command, if `level` is `profile`.
    profile: Option<String>,
    /// Mode after the command.
    mode: String,
    /// Whether the command ends the session.
    exits: bool,
}

/// Show what a device would answer, without connecting to it.
#[utoipa::path(post, path = "/devices/{id}/preview", tag = "devices",
    params(("id" = u32, Path)),
    request_body = PreviewRequest,
    responses(
        (status = 200, body = Preview),
        (status = 404, body = ErrorBody),
        (status = 422, description = "The mode does not exist", body = ErrorBody)))]
pub async fn preview(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
    JsonBody(request): JsonBody<PreviewRequest>,
) -> Result<Json<Preview>, ApiError> {
    let device = Arc::new(LiveDevice::new(state.fleet.device(id)?.device()));
    let username = request.username.as_deref().unwrap_or("admin");
    let mut session = Session::new(device, username);
    if let Some(mode) = &request.mode
        && !session.enter_mode(mode)
    {
        return Err(ApiError::invalid(format!("there is no mode {mode:?}")));
    }
    let failed = |e: mocknet_core::TemplateError| ApiError::invalid(e.to_string());
    let prompt = session.prompt().map_err(failed)?;
    let reply = session.run(&request.command).map_err(failed)?;
    let (output, exits) = match reply.step {
        Step::Output { text, .. } => (text, false),
        Step::Exit => (String::new(), true),
    };
    let (level, profile) = match reply.origin {
        Origin::Empty => (Level::Empty, None),
        Origin::Device => (Level::Device, None),
        Origin::Profile(name) => (Level::Profile, Some(name.to_string())),
        Origin::BuiltIn => (Level::BuiltIn, None),
        Origin::Unknown => (Level::Unknown, None),
    };
    Ok(Json(Preview {
        prompt,
        output,
        level,
        profile,
        mode: session.mode().to_owned(),
        exits,
    }))
}
