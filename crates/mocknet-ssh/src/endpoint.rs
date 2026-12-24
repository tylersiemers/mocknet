//! A device as clients reach it.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, PoisonError, RwLock};

use mocknet_core::{Device, Faults, LiveDevice};
use tokio_util::sync::CancellationToken;

/// A device together with its open connections and the faults to inject.
#[derive(Debug)]
pub struct Endpoint {
    device: Arc<LiveDevice>,
    faults: RwLock<Faults>,
    /// Connections made so far, which numbers them for random faults.
    connections: AtomicU64,
    /// Connections being served now.
    serving: AtomicU32,
    closed: CancellationToken,
}

impl Endpoint {
    pub fn new(device: Arc<Device>, faults: Faults) -> Self {
        Self {
            device: Arc::new(LiveDevice::new(device)),
            faults: RwLock::new(faults),
            connections: AtomicU64::new(0),
            serving: AtomicU32::new(0),
            closed: CancellationToken::new(),
        }
    }

    pub fn device(&self) -> Arc<Device> {
        self.device.get()
    }

    /// Applies new settings to open sessions, from their next command on.
    pub fn update(&self, device: Arc<Device>) {
        self.device.set(device);
    }

    pub fn faults(&self) -> Faults {
        *self.faults.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies to new connections, and to the next command of open ones.
    pub fn set_faults(&self, faults: Faults) {
        *self.faults.write().unwrap_or_else(PoisonError::into_inner) = faults;
    }

    /// Makes the next connection the first again, so that random faults repeat.
    pub fn restart_faults(&self) {
        self.connections.store(0, Relaxed);
    }

    /// Drops every connection, now and in the future.
    pub fn close(&self) {
        self.closed.cancel();
    }

    pub(crate) fn live(&self) -> &Arc<LiveDevice> {
        &self.device
    }

    pub(crate) async fn closed(&self) {
        self.closed.cancelled().await;
    }

    /// The number of a new connection.
    pub(crate) fn count_connection(&self) -> u64 {
        self.connections.fetch_add(1, Relaxed)
    }

    /// Takes one of the places for connections, if any is left.
    pub(crate) fn take_place(&self, limit: Option<u32>) -> Option<Place<'_>> {
        let before = self.serving.fetch_add(1, Relaxed);
        // Gives the place back at once if there was none.
        let place = Place(self);
        limit.is_none_or(|limit| before < limit).then_some(place)
    }
}

/// Gives the place back when dropped.
pub struct Place<'a>(&'a Endpoint);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.serving.fetch_sub(1, Relaxed);
    }
}
