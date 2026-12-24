//! Profiles, as JSON or as YAML.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, Request, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use mocknet_core::ProfileSource;
use serde::Serialize;
use utoipa::ToSchema;

use super::ApiState;
use super::error::{ApiError, ErrorBody, JsonBody, Path};
use crate::fleet::ProfileEntry;

const YAML: &str = "application/yaml";

#[derive(Debug, Serialize, ToSchema)]
pub struct ProfileSummary {
    name: String,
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
            let yaml = source.to_yaml().map_err(crate::fleet::FleetError::from)?;
            return Ok(Self { source, yaml });
        }
        let body = Bytes::from_request(request, state).await;
        let body = body.map_err(|e| ApiError::invalid(e.body_text()))?;
        let yaml = String::from_utf8(body.into());
        let yaml = yaml.map_err(|_| ApiError::invalid("the profile is not UTF-8 text"))?;
        let source = ProfileSource::from_yaml(&yaml).map_err(crate::fleet::FleetError::from)?;
        Ok(Self { source, yaml })
    }
}

/// List all profiles.
#[utoipa::path(get, path = "/profiles", tag = "profiles",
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
#[utoipa::path(post, path = "/profiles", tag = "profiles",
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
#[utoipa::path(get, path = "/profiles/{name}", tag = "profiles",
    params(("name" = String, Path)),
    responses((status = 200, body = ProfileDetail), (status = 404, body = ErrorBody)))]
pub async fn read(
    State(state): State<ApiState>,
    Path(name): Path<String>,
) -> Result<Json<ProfileDetail>, ApiError> {
    Ok(detail(&state, &state.fleet.profile(&name)?))
}

/// Replace a profile. Its devices change with their next command.
#[utoipa::path(put, path = "/profiles/{name}", tag = "profiles",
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

/// Delete a profile that no device or other profile uses.
#[utoipa::path(delete, path = "/profiles/{name}", tag = "profiles",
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

/// Export a profile as YAML.
#[utoipa::path(get, path = "/profiles/{name}/yaml", tag = "profiles",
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
