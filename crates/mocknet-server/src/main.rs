//! The MockNet server.

mod check;
mod config;

use std::error::Error;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use mocknet_api::{Activity, Addressing, ApiState, FileLimit, Fleet, Live, Setup, Store};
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
    if path == "check-profiles" {
        return check::run(args);
    }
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
    let addressing = config.addressing()?;
    let file_limit =
        FileLimit::raise().map_err(|e| format!("cannot read or raise the open file limit: {e}"))?;
    // First, so that no device can take its port.
    let api_listener = TcpListener::bind(config.api)
        .await
        .map_err(|e| format!("the API cannot listen on {}: {e}", config.api))?;

    let mut store = Store::open(&config.database).await?;
    let stored = store.load().await?;
    let new = stored.is_none();
    let profiles = match config.read_profiles() {
        Ok(profiles) => profiles,
        Err(e) if new => return Err(e.into()),
        Err(e) => {
            warn!("the built-in profiles are not updated: {e}");
            Vec::new()
        }
    };
    let built_in = profiles
        .iter()
        .map(|(source, yaml)| (source.name().to_owned(), yaml.clone()))
        .collect();
    let contents = match stored {
        Some(contents) => {
            if !config.devices.is_empty() || !config.bulk.is_empty() {
                info!(
                    "devices come from {}; those in {} only fill a new database",
                    config.database.display(),
                    path.display()
                );
            }
            contents
        }
        None => Fleet::plan(profiles, config.devices, config.bulk, config.fault_policies)?,
    };

    let activity = Arc::new(Activity::default());
    let options = Options {
        max_concurrent_handshakes: config.max_concurrent_handshakes,
    };
    let observer = Arc::clone(&activity) as Arc<dyn Observer>;
    let seed = config.seed;
    let server = match addressing {
        Addressing::Port { .. } => Server::with_ports(seed, options, observer),
        Addressing::Ip { port, .. } => Server::with_addresses(seed, port, options, observer)?,
    };
    let setup = Setup {
        seed,
        addressing,
        built_in,
        server,
        file_limit,
    };
    let fleet = Fleet::start(setup, store, contents, new).await?;
    let devices = fleet.devices().len();
    if !config.api.ip().is_loopback() {
        warn!(
            "the API has no login and listens on {}: whoever can reach that address can change \
             everything. In Docker, only the ports that you publish can be reached",
            config.api
        );
    }
    let live = Live::start(Arc::clone(&fleet), Arc::clone(&activity));
    let state = ApiState {
        fleet,
        activity,
        live,
    };
    let api = mocknet_api::router(state, &config.web);
    // Nobody can open the address that stands for all addresses.
    let mut shown = config.api;
    if shown.ip().is_unspecified() {
        shown.set_ip(Ipv4Addr::LOCALHOST.into());
    }
    info!(devices, "ready: open http://{shown}");
    tokio::select! {
        result = axum::serve(api_listener, api) => result?,
        result = asked_to_stop() => {
            result?;
            info!("shutting down");
        }
    }
    Ok(())
}

/// Waits for Ctrl-C, or for SIGTERM, which `docker stop` and systemd send.
async fn asked_to_stop() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}
