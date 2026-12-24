//! Listeners and connection setup.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mocknet_core::{Admission, Device, Dice};
use russh::SshId;
use russh::server::Config;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::endpoint::Endpoint;
use crate::handler::{Connection, login_methods};
use crate::host_key;
use crate::locator::{DeviceLocator, DeviceMap};
use crate::observer::{FaultKind, Observer};
use crate::visit::Visit;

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
/// How long an injected hang lasts if the client does not give up.
const MAX_HANG: Duration = Duration::from_secs(60 * 60);
/// Connections that may wait for the one listener of IP mode. The system lowers
/// this to its own limit, on Linux `net.core.somaxconn`.
const SHARED_BACKLOG: u32 = 65_535;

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
    /// The task that accepts connections on each port. Empty in IP mode, where
    /// one task does so for all devices.
    listeners: Mutex<HashMap<u16, JoinHandle<()>>>,
    shares_listener: bool,
    /// The listener of IP mode, until [`Self::start`].
    waiting: Mutex<Option<TcpListener>>,
    shared: Arc<Shared>,
}

struct Shared {
    seed: u64,
    locator: Box<dyn DeviceLocator>,
    observer: Arc<dyn Observer>,
    handshakes: Semaphore,
    accept_errors: LogThrottle,
}

/// The right to serve a device at an address, from [`Server::bind`].
#[derive(Debug)]
pub struct Binding {
    address: SocketAddr,
    /// Missing in IP mode.
    listener: Option<TcpListener>,
}

impl Server {
    /// Port mode: every device gets a listener of its own.
    pub fn with_ports(seed: u64, options: Options, observer: Arc<dyn Observer>) -> Self {
        let locator = Box::new(DeviceMap::<u16>::default());
        Self::new(seed, locator, false, options, observer)
    }

    /// IP mode: one listener on `port` of every local address. The address that
    /// a client connected to tells which device it wants. Clients have to wait
    /// until [`Self::start`].
    pub fn with_addresses(
        seed: u64,
        port: u16,
        options: Options,
        observer: Arc<dyn Observer>,
    ) -> Result<Self, ServerError> {
        let address = SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port);
        let listen = || {
            let socket = TcpSocket::new_v4()?;
            socket.set_reuseaddr(true)?;
            socket.bind(address)?;
            socket.listen(SHARED_BACKLOG)
        };
        let listener = listen().map_err(|source| ServerError::Listen { address, source })?;
        let locator = Box::new(DeviceMap::<IpAddr>::default());
        let server = Self::new(seed, locator, true, options, observer);
        *lock(&server.waiting) = Some(listener);
        Ok(server)
    }

    /// Lets clients in, once the first devices are there. Without them, the
    /// clients of IP mode would be sent away.
    pub fn start(&self) {
        if let Some(listener) = lock(&self.waiting).take() {
            tokio::spawn(accept(listener, Arc::clone(&self.shared)));
        }
    }

    fn new(
        seed: u64,
        locator: Box<dyn DeviceLocator>,
        shares_listener: bool,
        options: Options,
        observer: Arc<dyn Observer>,
    ) -> Self {
        Self {
            listeners: Mutex::default(),
            shares_listener,
            waiting: Mutex::default(),
            shared: Arc::new(Shared {
                seed,
                locator,
                observer,
                handshakes: Semaphore::new(options.max_concurrent_handshakes),
                accept_errors: LogThrottle::new(),
            }),
        }
    }

    /// Reserves an address without serving it yet, to learn whether it is free.
    pub async fn bind(&self, address: SocketAddr) -> Result<Binding, ServerError> {
        let listener = if self.shares_listener {
            None
        } else {
            let listener = TcpListener::bind(address).await;
            Some(listener.map_err(|source| ServerError::Listen { address, source })?)
        };
        Ok(Binding { address, listener })
    }

    pub fn serve(&self, binding: Binding, endpoint: Arc<Endpoint>) {
        let Binding { address, listener } = binding;
        self.shared.locator.insert(address, endpoint);
        if let Some(listener) = listener {
            let task = tokio::spawn(accept(listener, Arc::clone(&self.shared)));
            lock(&self.listeners).insert(address.port(), task);
        }
    }

    /// Stops serving an address. Connections made to it stay open.
    pub async fn stop(&self, address: SocketAddr) {
        let task = lock(&self.listeners).remove(&address.port());
        if let Some(task) = task {
            task.abort();
            // The port is only free once the task is gone.
            let _ = task.await;
        }
        self.shared.locator.remove(address);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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
        // No device has this address, or it is disabled. The listener already
        // accepted, so this is as close to refusing as it gets.
        return Ok(stream.set_zero_linger()?);
    };
    let _counted = Counted::new(shared.observer.as_ref());
    let device = endpoint.device().id();
    let dice = Dice::new(shared.seed, device, endpoint.count_connection());
    let visit = Visit::new(
        Arc::clone(&endpoint),
        Arc::clone(&shared.observer),
        peer,
        dice,
    );
    let faults = endpoint.faults();
    match dice.admission(&faults) {
        Admission::Serve => {}
        Admission::Refuse => {
            visit.report(FaultKind::ConnectionRefused);
            return Ok(stream.set_zero_linger()?);
        }
        Admission::Hang => {
            visit.report(FaultKind::ConnectionHung);
            return Ok(hang(stream, &endpoint).await?);
        }
    }
    let Some(_place) = endpoint.take_place(faults.session_limit()) else {
        visit.report(FaultKind::SessionLimit);
        return Ok(());
    };
    let visit = Arc::new(visit);
    tokio::select! {
        result = converse(stream, Arc::clone(&visit), shared) => result,
        () = endpoint.closed() => Ok(()),
        () = visit.dropped() => Ok(()),
    }
}

/// Never answers, but notices when the client gives up.
async fn hang(mut stream: TcpStream, endpoint: &Endpoint) -> std::io::Result<()> {
    let mut ignored = [0; 256];
    let given_up = async {
        while stream.read(&mut ignored).await? > 0 {}
        Ok(())
    };
    tokio::select! {
        result = given_up => result,
        () = endpoint.closed() => Ok(()),
        // A client whose computer is gone never says so.
        () = tokio::time::sleep(MAX_HANG) => Ok(()),
    }
}

/// Dropping the returned future ends the connection.
async fn converse(
    stream: TcpStream,
    visit: Arc<Visit>,
    shared: &Shared,
) -> Result<(), russh::Error> {
    let config = config(shared.seed, &visit.endpoint.device());
    // `Config::nodelay` only applies to sockets that `russh` accepts itself.
    // Without this every login waits for a delayed acknowledgement or two.
    stream.set_nodelay(true)?;

    let (key_exchanged, exchanged) = oneshot::channel();
    let handler = Connection::new(visit, key_exchanged);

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
