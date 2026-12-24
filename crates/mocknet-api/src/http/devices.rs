//! Devices, their custom commands, and previews.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use mocknet_core::{
    CommandSource, Device, EffectiveFaults, LiveDevice, Origin, PatternSource, Session, Step,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::ApiState;
use super::error::{ApiError, ErrorBody, JsonBody, Path, Query};
use crate::activity::DeviceActivity;
use crate::fleet::DeviceEntry;
use crate::model::{BulkDevices, Credentials, DeviceRecord, DeviceUpdate, NewDevice};

const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 1000;

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceSummary {
    id: u32,
    hostname: String,
    /// IP address to connect to.
    address: String,
    /// Port to connect to. In IP mode it is the same for every device.
    port: u16,
    profile: String,
    vendor: String,
    os: String,
    enabled: bool,
    credentials: Credentials,
    tags: BTreeSet<String>,
    /// How many custom commands the device has.
    custom_commands: usize,
    /// Whether a fault policy makes this device misbehave.
    has_faults: bool,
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
    faults: EffectiveFaults,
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
    let address = state.fleet.addressing().public(record);
    DeviceSummary {
        id: record.id,
        hostname: record.hostname.clone(),
        address: address.ip().to_string(),
        port: address.port(),
        profile: record.profile.clone(),
        vendor: profile.vendor().to_owned(),
        os: profile.os().to_owned(),
        enabled: record.enabled,
        credentials: record.credentials.clone(),
        tags: record.tags.clone(),
        custom_commands: record.commands.len(),
        has_faults: entry.has_faults(),
    }
}

fn detail(state: &ApiState, entry: &DeviceEntry) -> Json<DeviceDetail> {
    Json(DeviceDetail {
        summary: summary(state, entry),
        variables: entry.record.variables.clone(),
        values: entry.device().all_variables(),
        commands: entry.record.commands.clone(),
        faults: state.fleet.faults(&entry.record),
    })
}

/// Which devices to act on. All given conditions must hold.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeviceFilter {
    /// Part of the hostname, a tag or the port, in IP mode the address.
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
        let ip_mode = state.fleet.addressing().network().is_some();
        let matches = |entry: &Arc<DeviceEntry>| {
            let device = &entry.record;
            let contains = |text: &str| text.to_lowercase().contains(&search);
            let found = search.is_empty()
                || contains(&device.hostname)
                || device.tags.iter().any(|tag| contains(tag))
                || (!ip_mode && device.port.to_string().contains(&search))
                || (ip_mode
                    && device
                        .address
                        .is_some_and(|a| a.to_string().contains(&search)));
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
    /// In IP mode, by address.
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
#[utoipa::path(get, operation_id = "list_devices", path = "/devices", tag = "devices",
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
        Sort::Port => devices.sort_by_key(|entry| state.fleet.addressing().public(&entry.record)),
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

/// List only the IDs of devices, on all pages, to act on them afterwards.
#[utoipa::path(get, operation_id = "list_device_ids", path = "/devices/ids", tag = "devices",
    params(DeviceFilter),
    responses((status = 200, body = Vec<u32>)))]
pub async fn ids(
    State(state): State<ApiState>,
    Query(filter): Query<DeviceFilter>,
) -> Json<Vec<u32>> {
    let devices = filter.apply(&state);
    Json(devices.iter().map(|entry| entry.record.id).collect())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TagCount {
    tag: String,
    devices: usize,
}

/// List the tags in use.
#[utoipa::path(get, operation_id = "list_tags", path = "/tags", tag = "devices",
    responses((status = 200, body = Vec<TagCount>)))]
pub async fn tags(State(state): State<ApiState>) -> Json<Vec<TagCount>> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for entry in state.fleet.devices() {
        for tag in &entry.record.tags {
            match counts.get_mut(tag) {
                Some(count) => *count += 1,
                None => drop(counts.insert(tag.clone(), 1)),
            }
        }
    }
    let counts = counts.into_iter();
    Json(
        counts
            .map(|(tag, devices)| TagCount { tag, devices })
            .collect(),
    )
}

/// One change to many devices.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMany {
    ids: Vec<u32>,
    /// Disabling devices drops their sessions.
    enabled: Option<bool>,
    #[serde(default)]
    add_tags: BTreeSet<String>,
    #[serde(default)]
    remove_tags: BTreeSet<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Updated {
    updated: usize,
}

/// Enable, disable or tag many devices: all of them, or none.
#[utoipa::path(patch, operation_id = "update_devices", path = "/devices", tag = "devices",
    request_body = UpdateMany,
    responses(
        (status = 200, body = Updated),
        (status = 404, description = "An ID does not exist", body = ErrorBody),
        (status = 409, description = "A port is in use, or the open file limit is too low", body = ErrorBody),
        (status = 422, body = ErrorBody)))]
pub async fn update_many(
    State(state): State<ApiState>,
    JsonBody(request): JsonBody<UpdateMany>,
) -> Result<Json<Updated>, ApiError> {
    let UpdateMany {
        ids,
        enabled,
        add_tags,
        remove_tags,
    } = request;
    let change = move |device: &DeviceRecord| {
        let kept = device.tags.difference(&remove_tags);
        DeviceUpdate {
            enabled,
            tags: Some(kept.chain(&add_tags).cloned().collect()),
            ..DeviceUpdate::default()
        }
    };
    let updated = state.fleet.update_all(ids, change).await?;
    Ok(Json(Updated { updated }))
}

/// The devices to delete.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteMany {
    ids: BTreeSet<u32>,
}

/// Delete devices by ID: all of them, or none if one does not exist.
#[utoipa::path(post, operation_id = "delete_devices", path = "/devices/delete", tag = "devices",
    request_body = DeleteMany,
    responses(
        (status = 200, body = Deleted),
        (status = 404, description = "An ID does not exist", body = ErrorBody)))]
pub async fn delete_many(
    State(state): State<ApiState>,
    JsonBody(request): JsonBody<DeleteMany>,
) -> Result<Json<Deleted>, ApiError> {
    let deleted = request.ids.len();
    state
        .fleet
        .delete(request.ids.into_iter().collect())
        .await?;
    Ok(Json(Deleted { deleted }))
}

/// Create one device.
#[utoipa::path(post, operation_id = "create_device", path = "/devices", tag = "devices",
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
    /// Where to connect to the first and the last of them.
    first_address: String,
    first_port: u16,
    last_address: String,
    last_port: u16,
}

/// Create many similar devices: all of them, or none if one is not possible.
#[utoipa::path(post, operation_id = "create_devices", path = "/devices/bulk", tag = "devices",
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
    let public = |record| state.fleet.addressing().public(record);
    let (first_at, last_at) = (public(first), public(last));
    let body = BulkCreated {
        created: created.len(),
        first_id: first.id,
        last_id: last.id,
        first_address: first_at.ip().to_string(),
        first_port: first_at.port(),
        last_address: last_at.ip().to_string(),
        last_port: last_at.port(),
    };
    Ok((StatusCode::CREATED, Json(body)))
}

/// Like [`DeviceFilter`], but refuses names it does not know: a misspelled
/// condition must not delete more than intended.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct DeleteRequest {
    /// Part of the hostname, a tag or the port, in IP mode the address.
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
#[utoipa::path(delete, operation_id = "delete_matching_devices", path = "/devices", tag = "devices",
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
#[utoipa::path(get, operation_id = "read_device", path = "/devices/{id}", tag = "devices",
    params(("id" = u32, Path)),
    responses((status = 200, body = DeviceDetail), (status = 404, body = ErrorBody)))]
pub async fn read(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
) -> Result<Json<DeviceDetail>, ApiError> {
    Ok(detail(&state, state.fleet.device(id)?.as_ref()))
}

/// Change a device. Open sessions stay and change with their next command.
#[utoipa::path(patch, operation_id = "update_device", path = "/devices/{id}", tag = "devices",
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
    let entry = state.fleet.update(id, move |_| update.clone()).await?;
    Ok(detail(&state, &entry))
}

/// Delete a device and drop its sessions.
#[utoipa::path(delete, operation_id = "delete_device", path = "/devices/{id}", tag = "devices",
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
#[utoipa::path(get, operation_id = "list_commands", path = "/devices/{id}/commands", tag = "custom commands",
    params(("id" = u32, Path)),
    responses((status = 200, body = Vec<CommandSource>), (status = 404, body = ErrorBody)))]
pub async fn commands(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
) -> Result<Json<Vec<CommandSource>>, ApiError> {
    Ok(Json(state.fleet.device(id)?.record.commands.clone()))
}

/// Replace all custom commands of a device.
#[utoipa::path(put, operation_id = "replace_commands", path = "/devices/{id}/commands", tag = "custom commands",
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
    let change = move |_: &_| DeviceUpdate {
        commands: Some(commands.clone()),
        ..DeviceUpdate::default()
    };
    let entry = state.fleet.update(id, change).await?;
    Ok(Json(entry.record.commands.clone()))
}

/// Add one custom command to a device.
#[utoipa::path(post, operation_id = "add_command", path = "/devices/{id}/commands", tag = "custom commands",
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
    let change = move |device: &DeviceRecord| {
        let mut commands = device.commands.clone();
        commands.push(command.clone());
        DeviceUpdate {
            commands: Some(commands),
            ..DeviceUpdate::default()
        }
    };
    let entry = state.fleet.update(id, change).await?;
    Ok((StatusCode::CREATED, Json(entry.record.commands.clone())))
}

/// A command that a device answers, or would if another did not win.
#[derive(Debug, Serialize, ToSchema)]
pub struct EffectiveCommand {
    command: CommandSource,
    /// The profile that defines it, or nothing for a custom command.
    profile: Option<String>,
    /// Another command always answers instead.
    overridden: bool,
    /// The profile of that other command, or nothing for a custom command.
    overridden_by: Option<String>,
}

/// List every command of a device: its own, its profile's, then each parent
/// profile's.
#[utoipa::path(get, operation_id = "list_effective_commands", path = "/devices/{id}/effective-commands", tag = "custom commands",
    params(("id" = u32, Path)),
    responses((status = 200, body = Vec<EffectiveCommand>), (status = 404, body = ErrorBody)))]
pub async fn effective_commands(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
) -> Result<Json<Vec<EffectiveCommand>>, ApiError> {
    let entry = state.fleet.device(id)?;
    let mut levels = vec![(None, entry.record.commands.clone())];
    let mut next = Some(entry.record.profile.clone());
    while let Some(name) = next {
        let profile = state.fleet.profile(&name)?;
        levels.push((Some(name), profile.source.commands().to_vec()));
        next = profile.source.extends().map(str::to_owned);
    }

    let device = entry.device();
    let modes: Vec<String> = device.profile().modes().map(str::to_owned).collect();
    let mut session = Session::new(Arc::new(LiveDevice::new(device)), "admin");
    let mut commands: Vec<EffectiveCommand> = Vec::new();
    for (profile, sources) in levels {
        for command in sources {
            let winner = match &command.r#match {
                PatternSource::Text(text) => {
                    let modes = command.modes.as_ref().unwrap_or(&modes);
                    winner(&mut session, text, modes, profile.as_deref())
                }
                // What a regex matches cannot be listed, so only the same one
                // in a nearer level counts.
                PatternSource::Regex(_) => {
                    let text = command.r#match.to_string();
                    let same = |other: &&EffectiveCommand| {
                        other.profile != profile
                            && other.command.modes.is_none()
                            && other.command.r#match.to_string() == text
                    };
                    commands.iter().find(same).map(|c| c.profile.clone())
                }
            };
            commands.push(EffectiveCommand {
                command,
                profile: profile.clone(),
                overridden: winner.is_some(),
                overridden_by: winner.flatten(),
            });
        }
    }
    Ok(Json(commands))
}

/// The level that answers a command in all of its modes, if that is not the
/// level which defines it. The outer option is empty if there is none.
fn winner(
    session: &mut Session,
    command: &str,
    modes: &[String],
    own: Option<&str>,
) -> Option<Option<String>> {
    let mut winner = None;
    for mode in modes {
        session.enter_mode(mode);
        let level = match session.run(command).ok()?.origin {
            Origin::Device => None,
            Origin::Profile(name) => Some(name.to_string()),
            Origin::Empty | Origin::BuiltIn | Origin::Unknown => return None,
        };
        if level.as_deref() == own {
            return None;
        }
        winner = Some(level);
    }
    winner
}

/// List what clients last did on a device, newest first.
#[utoipa::path(get, operation_id = "read_device_activity", path = "/devices/{id}/activity", tag = "devices",
    params(("id" = u32, Path)),
    responses((status = 200, body = Vec<DeviceActivity>), (status = 404, body = ErrorBody)))]
pub async fn activity(
    State(state): State<ApiState>,
    Path(id): Path<u32>,
) -> Result<Json<Vec<DeviceActivity>>, ApiError> {
    state.fleet.device(id)?;
    Ok(Json(state.activity.device_activity(id)))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    pub command: String,
    /// By default the mode after login.
    pub mode: Option<String>,
    /// By default `admin`.
    pub username: Option<String>,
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
#[utoipa::path(post, operation_id = "preview_device", path = "/devices/{id}/preview", tag = "devices",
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
    answer(state.fleet.device(id)?.device(), &request).map(Json)
}

/// Runs one command in a session of its own.
pub fn answer(device: Arc<Device>, request: &PreviewRequest) -> Result<Preview, ApiError> {
    let device = Arc::new(LiveDevice::new(device));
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
    Ok(Preview {
        prompt,
        output,
        level,
        profile,
        mode: session.mode().to_owned(),
        exits,
    })
}
