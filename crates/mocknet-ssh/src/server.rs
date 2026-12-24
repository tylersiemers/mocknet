//! Listeners and connection setup.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mocknet_core::Device;
use russh::SshId;
use russh::server::Config;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::endpoint::Endpoint;
use crate::handler::{Connection, login_methods};
use crate::host_key;
use crate::locator::{DeviceLocator, PortMap};
use crate::observer::Observer;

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

/// Serves devices, which can come and go while it runs.
pub struct Server {
    ports: Arc<PortMap>,
    listen: IpAddr,
    /// The task that accepts connections on each port.
    listeners: Mutex<HashMap<u16, JoinHandle<()>>>,
    shared: Arc<Shared>,
}

struct Shared {
    seed: u64,
    locator: Arc<dyn DeviceLocator>,
    observer: Arc<dyn Observer>,
    handshakes: Semaphore,
    accept_errors: LogThrottle,
}

impl Server {
    pub fn new(seed: u64, listen: IpAddr, options: Options, observer: Arc<dyn Observer>) -> Self {
        let ports = Arc::new(PortMap::default());
        Self {
            ports: Arc::clone(&ports),
            listen,
            listeners: Mutex::default(),
            shared: Arc::new(Shared {
                seed,
                locator: ports,
                observer,
                handshakes: Semaphore::new(options.max_concurrent_handshakes),
                accept_errors: LogThrottle::new(),
            }),
        }
    }

    /// Opens a port without serving it yet, to learn whether it is free.
    pub async fn bind(&self, port: u16) -> Result<TcpListener, ServerError> {
        let address = SocketAddr::new(self.listen, port);
        TcpListener::bind(address)
            .await
            .map_err(|source| ServerError::Listen { address, source })
    }

    /// Serves a device on a port from [`Self::bind`].
    pub fn serve(&self, port: u16, listener: TcpListener, endpoint: Arc<Endpoint>) {
        self.ports.insert(port, endpoint);
        let task = tokio::spawn(accept(listener, Arc::clone(&self.shared)));
        self.listeners().insert(port, task);
    }

    /// Closes a port. Connections made through it stay open.
    pub async fn stop(&self, port: u16) {
        let task = self.listeners().remove(&port);
        if let Some(task) = task {
            task.abort();
            // The port is only free once the task is gone.
            let _ = task.await;
        }
        self.ports.remove(port);
    }

    fn listeners(&self) -> MutexGuard<'_, HashMap<u16, JoinHandle<()>>> {
        self.listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                let shared = Arc::clone(&shared);
                tokio::spawn(async move {
                    if let Err(e) = serve(stream, peer, &shared).await {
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

/// Counts a connection for as long as it exists.
struct Counted<'a>(&'a dyn Observer);

impl<'a> Counted<'a> {
    fn new(observer: &'a dyn Observer) -> Self {
        observer.connected();
        Self(observer)
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.disconnected();
    }
}

async fn serve(stream: TcpStream, peer: SocketAddr, shared: &Shared) -> Result<(), russh::Error> {
    let Some(endpoint) = shared.locator.locate(stream.local_addr()?) else {
        return Ok(());
    };
    let _counted = Counted::new(shared.observer.as_ref());
    tokio::select! {
        result = converse(stream, peer, &endpoint, shared) => result,
        () = endpoint.closed() => Ok(()),
    }
}

/// Dropping the returned future ends the connection.
async fn converse(
    stream: TcpStream,
    peer: SocketAddr,
    endpoint: &Arc<Endpoint>,
    shared: &Shared,
) -> Result<(), russh::Error> {
    let config = config(shared.seed, &endpoint.device());
    // `Config::nodelay` only applies to sockets that `russh` accepts itself.
    // Without this every login waits for a delayed acknowledgement or two.
    stream.set_nodelay(true)?;

    let (key_exchanged, exchanged) = oneshot::channel();
    let handler = Connection::new(
        Arc::clone(endpoint),
        Arc::clone(&shared.observer),
        peer,
        key_exchanged,
    );

    // This part only swaps version strings and costs next to nothing, so it is
    // not limited. A client that connects and says nothing takes no slot.
    let start = russh::server::start_stream(Arc::new(config), stream, handler);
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
        let next = self.next.load(Ordering::Relaxed);
        // Of several tasks that get here at once, one wins the exchange.
        now >= next
            && self
                .next
                .compare_exchange(
                    next,
                    now + Self::SECONDS,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                )
                .is_ok()
    }
}

/// Made for each connection, since a profile edit can change it. Deriving the
/// host key takes far less time than the key exchange that follows.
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
