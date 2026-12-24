//! The REST API.

mod devices;
mod error;
mod export;
mod live;
mod profiles;
mod web;

use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;

use axum::routing::{any, get};
use axum::{Json, Router};
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::activity::Activity;
use crate::fleet::Fleet;
use crate::live::Live;

#[derive(Clone)]
pub struct ApiState {
    pub fleet: Arc<Fleet>,
    pub activity: Arc<Activity>,
    pub live: Arc<Live>,
    /// Where clients find the devices, which is not always where MockNet listens.
    pub address: IpAddr,
}

#[derive(OpenApi)]
#[openapi(info(
    title = "MockNet",
    description = "Manage simulated network devices and watch what clients do with them."
))]
struct Document;

fn routes() -> OpenApiRouter<ApiState> {
    let api = OpenApiRouter::new()
        .routes(routes!(profiles::list, profiles::create))
        .routes(routes!(profiles::read, profiles::replace, profiles::delete))
        .routes(routes!(profiles::export))
        .routes(routes!(profiles::preview))
        .routes(routes!(
            devices::list,
            devices::create,
            devices::update_many,
            devices::delete_matching
        ))
        .routes(routes!(devices::ids))
        .routes(routes!(devices::delete_many))
        .routes(routes!(devices::tags))
        .routes(routes!(devices::create_bulk))
        .routes(routes!(export::devices))
        .routes(routes!(devices::read, devices::update, devices::delete))
        .routes(routes!(
            devices::commands,
            devices::replace_commands,
            devices::add_command
        ))
        .routes(routes!(devices::effective_commands))
        .routes(routes!(devices::activity))
        .routes(routes!(devices::preview))
        .routes(routes!(live::events))
        .routes(routes!(live::current))
        .routes(routes!(live::history))
        .routes(routes!(live::top_commands))
        .routes(routes!(
            live::unmatched_commands,
            live::clear_unmatched_commands
        ));
    OpenApiRouter::with_openapi(Document::openapi())
        .nest("/api/v1", api)
        .routes(routes!(live::prometheus))
}

/// The OpenAPI description, from which the web UI's types are generated.
pub fn openapi() -> utoipa::openapi::OpenApi {
    routes().split_for_parts().1
}

/// The API and, from the folder `web`, the web UI.
pub fn router(state: ApiState, web: &Path) -> Router {
    let (router, document) = routes().split_for_parts();
    let document = Arc::new(document);
    router
        .route(
            "/api/v1/openapi.json",
            get(async move || Json(document.as_ref().clone())),
        )
        .route("/api/{*path}", any(async || error::ApiError::no_route()))
        .with_state(state)
        .merge(web::router(web))
}

#[cfg(test)]
mod tests;
