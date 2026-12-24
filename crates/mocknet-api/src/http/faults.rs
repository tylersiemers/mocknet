//! Fault policies, and what they did so far.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use mocknet_core::FaultPolicy;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::ApiState;
use super::error::{ApiError, ErrorBody, JsonBody, Path};
use crate::activity::FaultCounts;
use crate::fleet::FleetError;
use crate::store::Policies;

#[derive(Debug, Serialize, ToSchema)]
pub struct PolicyDetail {
    #[serde(flatten)]
    policy: FaultPolicy,
    /// How many devices the policy reaches. None while it is disabled.
    reaches: usize,
}

fn not_found(name: &str) -> FleetError {
    FleetError::NotFound(format!("fault policy named {name:?}"))
}

fn details(state: &ApiState, policies: impl IntoIterator<Item = FaultPolicy>) -> Vec<PolicyDetail> {
    let devices = state.fleet.devices();
    let detail = |policy: FaultPolicy| {
        let reached = devices.iter().map(|entry| &entry.record);
        let reached = reached.filter(|record| policy.applies_to(record.id, &record.tags));
        PolicyDetail {
            reaches: reached.count(),
            policy,
        }
    };
    policies.into_iter().map(detail).collect()
}

fn detail(state: &ApiState, name: &str) -> Result<Json<PolicyDetail>, ApiError> {
    let policy = state.fleet.policies().remove(name);
    let detail = details(state, policy).pop();
    Ok(Json(detail.ok_or_else(|| not_found(name))?))
}

/// List the fault policies by name.
#[utoipa::path(get, operation_id = "list_fault_policies", path = "/faults/policies", tag = "faults",
    responses((status = 200, body = Vec<PolicyDetail>)))]
pub async fn list(State(state): State<ApiState>) -> Json<Vec<PolicyDetail>> {
    Json(details(&state, state.fleet.policies().into_values()))
}

/// Create a fault policy.
///
/// When several policies reach a device, each setting comes from the nearest
/// one that has it: first those that name the device, then those that name one
/// of its tags, then those for the fleet. Among equals, the first by name wins.
#[utoipa::path(post, operation_id = "create_fault_policy", path = "/faults/policies", tag = "faults",
    request_body = FaultPolicy,
    responses(
        (status = 201, body = PolicyDetail),
        (status = 409, description = "The name is taken", body = ErrorBody),
        (status = 422, body = ErrorBody)))]
pub async fn create(
    State(state): State<ApiState>,
    JsonBody(policy): JsonBody<FaultPolicy>,
) -> Result<(StatusCode, Json<PolicyDetail>), ApiError> {
    let name = policy.name.clone();
    let create = move |policies: &mut Policies| {
        if policies.contains_key(&policy.name) {
            let name = &policy.name;
            let message = format!("there already is a fault policy named {name:?}");
            return Err(FleetError::Conflict(message));
        }
        policies.insert(policy.name.clone(), policy);
        Ok(())
    };
    state.fleet.change_policies(create).await?;
    Ok((StatusCode::CREATED, detail(&state, &name)?))
}

/// Read a fault policy.
#[utoipa::path(get, operation_id = "read_fault_policy", path = "/faults/policies/{name}", tag = "faults",
    params(("name" = String, Path)),
    responses((status = 200, body = PolicyDetail), (status = 404, body = ErrorBody)))]
pub async fn read(
    State(state): State<ApiState>,
    Path(name): Path<String>,
) -> Result<Json<PolicyDetail>, ApiError> {
    detail(&state, &name)
}

/// Replace a fault policy.
#[utoipa::path(put, operation_id = "replace_fault_policy", path = "/faults/policies/{name}", tag = "faults",
    params(("name" = String, Path)),
    request_body = FaultPolicy,
    responses(
        (status = 200, body = PolicyDetail),
        (status = 404, body = ErrorBody),
        (status = 409, description = "The port of a device that no longer refuses connections is in use", body = ErrorBody),
        (status = 422, body = ErrorBody)))]
pub async fn replace(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    JsonBody(policy): JsonBody<FaultPolicy>,
) -> Result<Json<PolicyDetail>, ApiError> {
    if policy.name != name {
        return Err(ApiError::invalid("a fault policy cannot be renamed"));
    }
    let key = name.clone();
    let replace = move |policies: &mut Policies| {
        *policies.get_mut(&key).ok_or_else(|| not_found(&key))? = policy;
        Ok(())
    };
    state.fleet.change_policies(replace).await?;
    detail(&state, &name)
}

/// Delete a fault policy.
#[utoipa::path(delete, operation_id = "delete_fault_policy", path = "/faults/policies/{name}", tag = "faults",
    params(("name" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn delete(
    State(state): State<ApiState>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    let delete = move |policies: &mut Policies| {
        let deleted = policies.remove(&name);
        deleted.map(drop).ok_or_else(|| not_found(&name))
    };
    state.fleet.change_policies(delete).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Devices to add to a policy or to take out of it, by ID.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyDevices {
    #[serde(default)]
    add: BTreeSet<u32>,
    /// Devices that the policy reaches in another way stay affected.
    #[serde(default)]
    remove: BTreeSet<u32>,
}

/// Apply a fault policy to more devices, or to fewer.
#[utoipa::path(patch, operation_id = "change_fault_policy_devices", path = "/faults/policies/{name}/devices", tag = "faults",
    params(("name" = String, Path)),
    request_body = PolicyDevices,
    responses(
        (status = 200, body = PolicyDetail),
        (status = 404, body = ErrorBody),
        (status = 422, description = "A device does not exist", body = ErrorBody)))]
pub async fn change_devices(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    JsonBody(PolicyDevices { add, remove }): JsonBody<PolicyDevices>,
) -> Result<Json<PolicyDetail>, ApiError> {
    let key = name.clone();
    let change = move |policies: &mut Policies| {
        let policy = policies.get_mut(&key).ok_or_else(|| not_found(&key))?;
        policy.devices.retain(|id| !remove.contains(id));
        policy.devices.extend(add);
        Ok(())
    };
    state.fleet.change_policies(change).await?;
    detail(&state, &name)
}

/// Count the faults that were injected since the server started.
#[utoipa::path(get, operation_id = "read_injected_faults", path = "/faults/injected", tag = "faults",
    responses((status = 200, body = FaultCounts)))]
pub async fn injected(State(state): State<ApiState>) -> Json<FaultCounts> {
    Json(state.activity.fault_counts())
}

/// Repeat the random faults from the start, as after a restart of the server.
///
/// Random faults depend on the seed, the device, and how many connections that
/// device had before. This sets the number of connections back to zero.
#[utoipa::path(post, operation_id = "restart_faults", path = "/faults/restart", tag = "faults",
    responses((status = 204)))]
pub async fn restart(State(state): State<ApiState>) -> StatusCode {
    state.fleet.restart_faults();
    StatusCode::NO_CONTENT
}
