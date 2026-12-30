pub mod backup;
mod checklist;
pub mod cli_agent;
mod collab_checklist;
mod collab_rounds;
pub mod config;
pub mod db;
pub mod error;
pub mod http_agent;
pub mod http_common;
pub mod http_public;
pub mod migrate;
pub mod model;
pub mod private_site;
pub mod relay;
pub mod state;
pub mod supervision;
pub mod workflow;

use axum::routing::{any, get};
use axum::Router;
use std::sync::Arc;

pub fn build_router(state: Arc<state::AppState>) -> Router {
    Router::new()
        .route(
            "/api/files",
            get(http_public::get_files)
                .put(http_public::put_files)
                .delete(http_public::delete_files),
        )
        .route(
            "/api/inbox",
            get(http_public::get_inbox)
                .put(http_public::put_inbox)
                .delete(http_public::delete_inbox),
        )
        .route(
            "/api/texts",
            get(http_public::get_texts)
                .post(http_public::post_text)
                .delete(http_public::delete_texts),
        )
        .route("/api/info", get(http_public::get_info))
        .route(
            "/api/local/admin-key",
            get(http_public::get_local_admin_key),
        )
        .route(
            "/download/{name}",
            get(http_public::download_shared).head(http_public::download_shared),
        )
        .route(
            "/received/{name}",
            get(http_public::download_inbox).head(http_public::download_inbox),
        )
        .route("/agent/doc", any(http_agent::agent_dispatch))
        .route("/api/agent/{*rest}", any(http_agent::agent_dispatch))
        .fallback(http_public::serve_static_or_404)
        .with_state(state)
}
