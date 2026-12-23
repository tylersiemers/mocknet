//! Listeners and connection setup.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use mocknet_core::Device;
use russh::SshId;
use russh::server::Config;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tracing::{debug, warn};

use crate::handler::{Connection, login_methods};
use crate::host_key;
use crate::locator::DeviceLocator;

const DEFAULT_SSH_VERSION: &str = "MockNet";
const REJECTION_DELAY: Duration = Duration::from_secs(1);
const CHANNEL_WINDOW: u32 = 64 * 1024;
const MAX_CHANNELS: usize = 10;

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("cannot listen on {address}: {source}")]
    Listen {
        address: SocketAddr,
        source: std::io::Error,
    },
}

/// Bound listeners, ready to serve.
pub struct Server {
    listeners: Vec<TcpListener>,
    shared: Arc<Shared>,
}

struct Shared {
    locator: Box<dyn DeviceLocator>,
    /// SSH settings by device ID, including each device's host key.
    configs: HashMap<u32, Arc<Config>>,
}

impl Server {
    /// Opens every listener, so that a port conflict is reported at startup.
    pub async fn bind<'a>(
        seed: u64,
        addresses: impl IntoIterator<Item = SocketAddr>,
        devices: impl IntoIterator<Item = &'a Device>,
        locator: impl DeviceLocator,
    ) -> Result<Self, ServerError> {
        let mut listeners = Vec::new();
        for address in addresses {
            let listener = TcpListener::bind(address)
                .await
                .map_err(|source| ServerError::Listen { address, source })?;
            listeners.push(listener);
        }
        let configs = devices
            .into_iter()
            .map(|device| (device.id(), Arc::new(config(seed, device))))
            .collect();
        Ok(Self {
            listeners,
            shared: Arc::new(Shared {
                locator: Box::new(locator),
                configs,
            }),
        })
    }

    /// Serves until the returned future is dropped.
    pub async fn run(self) {
        let mut tasks = JoinSet::new();
        for listener in self.listeners {
            tasks.spawn(accept(listener, Arc::clone(&self.shared)));
        }
        while tasks.join_next().await.is_some() {}
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                let shared = Arc::clone(&shared);
                tokio::spawn(async move {
                    if let Err(e) = serve(stream, &shared).await {
                        debug!(%peer, error = %e, "connection ended");
                    }
                });
            }
            Err(e) => {
                // Usually out of file descriptors; give sessions time to end.
                warn!(error = %e, "could not accept a connection");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

async fn serve(stream: TcpStream, shared: &Shared) -> Result<(), russh::Error> {
    let Some(device) = shared.locator.locate(stream.local_addr()?) else {
        return Ok(());
    };
    let Some(config) = shared.configs.get(&device.id()) else {
        return Ok(());
    };
    russh::server::run_stream(Arc::clone(config), stream, Connection::new(device))
        .await?
        .await
}

fn config(seed: u64, device: &Device) -> Config {
    let version = device.profile().ssh_version();
    let version = version.unwrap_or(DEFAULT_SSH_VERSION);
    // `Config` cannot be built with a struct literal outside its crate.
    let mut config = Config::default();
    config.server_id = SshId::Standard(format!("SSH-2.0-{version}").into());
    config.methods = login_methods();
    config.keys = vec![host_key::derive(seed, device.id())];
    config.auth_rejection_time = REJECTION_DELAY;
    // Clients start with a "none" attempt to learn the methods.
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    config.window_size = CHANNEL_WINDOW;
    config.max_channels = MAX_CHANNELS;
    config.nodelay = true;
    config
}
