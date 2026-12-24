//! Profiles, as JSON or as YAML.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, Request, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use mocknet_core::ProfileSource;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::ApiState;
use super::devices::{Preview, PreviewRequest, answer};
use super::error::{ApiError, ErrorBody, JsonBody, Path};
use crate::built_in::BuiltInProfile;
use crate::fleet::{FleetError, ProfileEntry};

const YAML: &str = "application/yaml";

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum Origin {
    /// It comes with MockNet and is updated with it.
    BuiltIn,
    /// It comes with MockNet, and the user changed it. Updates keep the changes.
    Edited,
    /// The user made it.
    Own,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProfileSummary {
    name: String,
    origin: Origin,
    /// Parent profile.
    extends: Option<String>,
    vendor: String,
    os: String,
    /// Commands of this profile itself, without its parents'.
    commands: usize,
    /// Devices that use this profile directly.
    devices: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProfileDetail {
    #[serde(flatten)]
    summary: ProfileSummary,
    /// The profile as written, without what it inherits. Send this back,
    /// changed, to edit the profile.
    source: ProfileSource,
}

fn summary(entry: &ProfileEntry, devices: usize) -> ProfileSummary {
    ProfileSummary {
        name: entry.source.name().to_owned(),
        origin: match &entry.base {
            None => Origin::Own,
            Some(base) if *base == entry.yaml => Origin::BuiltIn,
            Some(_) => Origin::Edited,
        },
        extends: entry.source.extends().map(str::to_owned),
        vendor: entry.compiled.vendor().to_owned(),
        os: entry.compiled.os().to_owned(),
        commands: entry.source.commands().len(),
        devices,
    }
}

fn detail(state: &ApiState, entry: &ProfileEntry) -> Json<ProfileDetail> {
    let counts = state.fleet.device_counts();
    let devices = counts.get(entry.source.name()).copied().unwrap_or(0);
    Json(ProfileDetail {
        summary: summary(entry, devices),
        source: entry.source.as_ref().clone(),
    })
}

/// A profile sent as JSON or YAML. YAML is stored as it is, with its comments.
pub struct ProfileBody {
    source: ProfileSource,
    yaml: String,
}

impl<S: Send + Sync> FromRequest<S> for ProfileBody {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        let content_type = request.headers().get(header::CONTENT_TYPE);
        let content_type = content_type.and_then(|value| value.to_str().ok());
        let content_type = content_type.and_then(|value| value.split(';').next());
        if content_type.is_none_or(|value| value.trim() != YAML) {
            let JsonBody(source) = JsonBody::<ProfileSource>::from_request(request, state).await?;
            let yaml = source.to_yaml().map_err(FleetError::from)?;
            return Ok(Self { source, yaml });
        }
        let body = Bytes::from_request(request, state).await;
        let body = body.map_err(|e| ApiError::invalid(e.body_text()))?;
        let yaml = String::from_utf8(body.into());
        let yaml = yaml.map_err(|_| ApiError::invalid("the profile is not UTF-8 text"))?;
        let source = ProfileSource::from_yaml(&yaml).map_err(FleetError::from)?;
        Ok(Self { source, yaml })
    }
}

/// List all profiles.
#[utoipa::path(get, operation_id = "list_profiles", path = "/profiles", tag = "profiles",
    responses((status = 200, body = Vec<ProfileSummary>)))]
pub async fn list(State(state): State<ApiState>) -> Json<Vec<ProfileSummary>> {
    let counts = state.fleet.device_counts();
    let profiles = state.fleet.profiles();
    let summary = |entry: &ProfileEntry| {
        let devices = counts.get(entry.source.name()).copied().unwrap_or(0);
        summary(entry, devices)
    };
    Json(profiles.iter().map(summary).collect())
}

/// Create or import a profile.
#[utoipa::path(post, operation_id = "create_profile", path = "/profiles", tag = "profiles",
    request_body(content((ProfileSource = "application/json"), (String = "application/yaml"))),
    responses(
        (status = 201, body = ProfileDetail),
        (status = 409, description = "The name is taken", body = ErrorBody),
        (status = 422, description = "The profile has a mistake", body = ErrorBody)))]
pub async fn create(
    State(state): State<ApiState>,
    body: ProfileBody,
) -> Result<(StatusCode, Json<ProfileDetail>), ApiError> {
    let entry = state.fleet.put_profile(body.source, body.yaml, false);
    Ok((StatusCode::CREATED, detail(&state, &entry.await?)))
}

/// Read a profile.
#[utoipa::path(get, operation_id = "read_profile", path = "/profiles/{name}", tag = "profiles",
    params(("name" = String, Path)),
    responses((status = 200, body = ProfileDetail), (status = 404, body = ErrorBody)))]
pub async fn read(
    State(state): State<ApiState>,
    Path(name): Path<String>,
) -> Result<Json<ProfileDetail>, ApiError> {
    Ok(detail(&state, &state.fleet.profile(&name)?))
}

/// Replace a profile. Its devices change with their next command.
#[utoipa::path(put, operation_id = "replace_profile", path = "/profiles/{name}", tag = "profiles",
    params(("name" = String, Path)),
    request_body(content((ProfileSource = "application/json"), (String = "application/yaml"))),
    responses(
        (status = 200, body = ProfileDetail),
        (status = 404, body = ErrorBody),
        (status = 422, description = "The profile has a mistake, or breaks a device or a child profile", body = ErrorBody)))]
pub async fn replace(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    body: ProfileBody,
) -> Result<Json<ProfileDetail>, ApiError> {
    if body.source.name() != name {
        return Err(ApiError::invalid(format!(
            "a profile cannot be renamed, but its name is {:?} instead of {name:?}",
            body.source.name()
        )));
    }
    let entry = state.fleet.put_profile(body.source, body.yaml, true);
    Ok(detail(&state, &entry.await?))
}

/// List the profiles that come with this version of MockNet, and how the stored
/// ones differ. It also names those that were deleted, which can be restored.
#[utoipa::path(get, operation_id = "list_built_in_profiles", path = "/built-in-profiles", tag = "profiles",
    responses((status = 200, body = Vec<BuiltInProfile>)))]
pub async fn list_built_in(State(state): State<ApiState>) -> Json<Vec<BuiltInProfile>> {
    Json(state.fleet.built_in_profiles())
}

/// Restore a built-in profile to the version of this release. This drops all
/// changes to it, or replaces a profile of the same name, or brings back a
/// deleted one. Its devices change with their next command.
#[utoipa::path(post, operation_id = "restore_built_in_profile", path = "/built-in-profiles/{name}/restore",
    tag = "profiles", params(("name" = String, Path)),
    responses(
        (status = 200, body = ProfileDetail),
        (status = 404, body = ErrorBody),
        (status = 422, description = "The profile would break a device or a child profile", body = ErrorBody)))]
pub async fn restore(
    State(state): State<ApiState>,
    Path(name): Path<String>,
) -> Result<Json<ProfileDetail>, ApiError> {
    let entry = state.fleet.restore_profile(name).await?;
    Ok(detail(&state, &entry))
}

/// Delete a profile that no device or other profile uses. Updates do not add a
/// deleted built-in profile again.
#[utoipa::path(delete, operation_id = "delete_profile", path = "/profiles/{name}", tag = "profiles",
    params(("name" = String, Path)),
    responses(
        (status = 204),
        (status = 404, body = ErrorBody),
        (status = 409, description = "The profile is in use", body = ErrorBody)))]
pub async fn delete(
    State(state): State<ApiState>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.fleet.delete_profile(name).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfilePreviewRequest {
    /// The profile, which need not be saved.
    yaml: String,
    /// Lend the hostname, the ID and, if it uses the profile or its parent, the
    /// variables of this device. By default a made-up device is used.
    device_id: Option<u32>,
    command: String,
    /// By default the mode after login.
    mode: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProfilePreview {
    #[serde(flatten)]
    preview: Preview,
    /// Every mode of the profile, inherited ones included.
    modes: Vec<String>,
}

/// Check a profile and show what a device of it would answer, without saving
/// it. Saving can still fail if the profile breaks one of its devices.
#[utoipa::path(post, operation_id = "preview_profile", path = "/profiles/preview", tag = "profiles",
    request_body = ProfilePreviewRequest,
    responses(
        (status = 200, body = ProfilePreview),
        (status = 404, description = "The device does not exist", body = ErrorBody),
        (status = 422, description = "The profile has a mistake, or the mode does not exist", body = ErrorBody)))]
pub async fn preview(
    State(state): State<ApiState>,
    JsonBody(request): JsonBody<ProfilePreviewRequest>,
) -> Result<Json<ProfilePreview>, ApiError> {
    let source = ProfileSource::from_yaml(&request.yaml).map_err(FleetError::from)?;
    let device = state.fleet.try_profile(source, request.device_id).await?;
    let modes = device.profile().modes().map(str::to_owned).collect();
    let request = PreviewRequest {
        command: request.command,
        mode: request.mode,
        username: None,
    };
    let preview = answer(device, &request)?;
    Ok(Json(ProfilePreview { preview, modes }))
}

/// Export a profile as YAML.
#[utoipa::path(get, operation_id = "export_profile", path = "/profiles/{name}/yaml", tag = "profiles",
    params(("name" = String, Path)),
    responses(
        (status = 200, body = String, content_type = "application/yaml"),
        (status = 404, body = ErrorBody)))]
pub async fn export(
    State(state): State<ApiState>,
    Path(name): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let entry = state.fleet.profile(&name)?;
    Ok(([(header::CONTENT_TYPE, YAML)], entry.yaml.to_string()))
}
