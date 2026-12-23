//! The MockNet server.

mod config;

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use mocknet_ssh::{PortMap, Server};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use config::Fleet;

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
    let Fleet { seed, devices } = Fleet::load(&path)?;
    let locator = PortMap::new(
        devices
            .iter()
            .map(|(address, device)| (address.port(), Arc::clone(device))),
    );
    let server = Server::bind(
        seed,
        devices.iter().map(|(address, _)| *address),
        devices.iter().map(|(_, device)| device.as_ref()),
        locator,
    )
    .await?;
    for (address, device) in &devices {
        info!(device = device.hostname(), %address, "ready");
    }
    tokio::select! {
        () = server.run() => {}
        result = tokio::signal::ctrl_c() => {
            result?;
            info!("shutting down");
        }
    }
    Ok(())
}
