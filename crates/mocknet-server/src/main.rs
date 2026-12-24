//! The MockNet server.

mod config;

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use mocknet_api::{Activity, ApiState, FileLimit, Fleet, Live, Store};
use mocknet_ssh::{Observer, Options, Server};
use tokio::net::TcpListener;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use config::Config;

#[tokio::main]
async fn main() -> ExitCode {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();

    let mut args = std::env::args_os().skip(1);
    let path = args.next().unwrap_or_else(|| "mocknet.yaml".into());
    if args.next().is_some() {
        error!("usage: mocknet-server [CONFIG]");
        return ExitCode::FAILURE;
    }
    match run(path.into()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(path: PathBuf) -> Result<(), Box<dyn Error>> {
    let config = Config::load(&path)?;
    let file_limit =
        FileLimit::raise().map_err(|e| format!("cannot read or raise the open file limit: {e}"))?;
    // First, so that no device can take its port.
    let api_listener = TcpListener::bind(config.api)
        .await
        .map_err(|e| format!("the API cannot listen on {}: {e}", config.api))?;

    let mut store = Store::open(&config.database).await?;
    let stored = store.load().await?;
    let new = stored.is_none();
    let address = config.advertised();
    let contents = match stored {
        Some(contents) => {
            if !config.devices.is_empty() || !config.bulk.is_empty() {
                info!(
                    "devices and profiles come from {}; those in {} only fill a new database",
                    config.database.display(),
                    path.display()
                );
            }
            contents
        }
        None => Fleet::plan(config.read_profiles()?, config.devices, config.bulk)?,
    };

    let activity = Arc::new(Activity::default());
    let options = Options {
        max_concurrent_handshakes: config.max_concurrent_handshakes,
    };
    let observer = Arc::clone(&activity) as Arc<dyn Observer>;
    let server = Server::new(config.seed, config.listen, options, observer);
    let fleet = Fleet::start(config.seed, server, file_limit, store, contents, new).await?;
    let devices = fleet.devices().len();
    if !config.api.ip().is_loopback() {
        warn!(
            "the API has no login, and other computers can reach it at {}",
            config.api
        );
    }
    let live = Live::start(Arc::clone(&fleet), Arc::clone(&activity));
    let state = ApiState {
        fleet,
        activity,
        live,
        address,
    };
    let api = mocknet_api::router(state, &config.web);
    info!(devices, "ready: open http://{}", config.api);
    tokio::select! {
        result = axum::serve(api_listener, api) => result?,
        result = tokio::signal::ctrl_c() => {
            result?;
            info!("shutting down");
        }
    }
    Ok(())
}
