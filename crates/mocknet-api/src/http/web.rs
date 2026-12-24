//! The web UI: the files that `npm run build` leaves in `web/out`.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

const NOT_BUILT: &str = "The web UI is not built. In MockNet's folder, run\n\n    \
    cd web && npm ci && npm run build\n\nand reload this page. \
    The API works without it: see /api/v1/openapi.json.\n";

/// Serves the folder, which can also appear or change later.
pub fn router(folder: &Path) -> Router {
    let not_found: Arc<Path> = folder.join("404.html").into();
    let missing = get(move || missing(not_found));
    let files = ServeDir::new(folder).not_found_service(missing);
    let set = SetResponseHeaderLayer::if_not_present;
    Router::new()
        .fallback_service(files)
        // Without this, browsers may keep using the files of an earlier build.
        .layer(set(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        // No other site may show the UI in a frame and trick people into clicks.
        .layer(set(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
}

async fn missing(page: Arc<Path>) -> Response {
    match tokio::fs::read_to_string(page).await {
        Ok(page) => (StatusCode::NOT_FOUND, Html(page)).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, NOT_BUILT).into_response(),
    }
}
