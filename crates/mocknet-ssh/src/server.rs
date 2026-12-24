//! Listeners and connection setup.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mocknet_core::Device;
use russh::SshId;
use russh::server::Config;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinSet;
use tracing::{debug, warn};

use crate::handler::{Connection, login_methods};
use crate::host_key;
use crate::locator::DeviceLocator;

const DEFAULT_SSH_VERSION: &str = "MockNet";
const REJECTION_DELAY: Duration = Duration::from_secs(1);
/// How long one connection may occupy a handshake slot. A handshake can take
/// longer without being cut off, for example while a person is asked to confirm
/// the host key, but then no longer counts towards the limit.
const HANDSHAKE_SLOT_TIME: Duration = Duration::from_secs(1);
/// How long a client may take to identify itself as an SSH client.
const IDENTIFICATION_TIMEOUT: Duration = Duration::from_secs(60);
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

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Key exchanges that may run at once. Further connections wait their turn,
    /// so that a storm of them is served in order.
    pub max_concurrent_handshakes: usize,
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
    handshakes: Semaphore,
    accept_errors: LogThrottle,
}

impl Server {
    /// Opens every listener, so that a port conflict is reported at startup.
    pub async fn bind<'a>(
        seed: u64,
        addresses: impl IntoIterator<Item = SocketAddr>,
        devices: impl IntoIterator<Item = &'a Device>,
        locator: impl DeviceLocator,
        options: Options,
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
                handshakes: Semaphore::new(options.max_concurrent_handshakes),
                accept_errors: LogThrottle::new(),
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
                // Every listener can hit this at once, so do not log each time.
                if shared.accept_errors.ready() {
                    warn!(error = %e, "could not accept connections; they wait until sessions end");
                }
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
    // `Config::nodelay` only applies to sockets that `russh` accepts itself.
    // Without this every login waits for a delayed acknowledgement or two.
    stream.set_nodelay(true)?;

    let (key_exchanged, exchanged) = oneshot::channel();
    let handler = Connection::new(device, key_exchanged);

    // This part only swaps version strings and costs next to nothing, so it is
    // not limited. A client that connects and says nothing takes no slot.
    let start = russh::server::start_stream(Arc::clone(config), stream, handler);
    let (_handle, session) = tokio::time::timeout(IDENTIFICATION_TIMEOUT, start)
        .await
        .map_err(|_| russh::Error::ConnectionTimeout)??;
    let mut session = pin!(session);

    let slot = shared.handshakes.acquire().await;
    tokio::select! {
        result = &mut session => return result,
        _ = exchanged => {}
        () = tokio::time::sleep(HANDSHAKE_SLOT_TIME) => {}
    }
    drop(slot);
    session.await
}

/// Lets a repeated message through at most once every few seconds.
struct LogThrottle {
    start: Instant,
    /// Seconds after `start` from which the next message may be logged.
    next: AtomicU64,
}

impl LogThrottle {
    const SECONDS: u64 = 5;

    fn new() -> Self {
        Self {
            start: Instant::now(),
            next: AtomicU64::new(0),
        }
    }

    fn ready(&self) -> bool {
        let now = self.start.elapsed().as_secs();
        self.next
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                (now >= next).then_some(now + Self::SECONDS)
            })
            .is_ok()
    }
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
    config
}
