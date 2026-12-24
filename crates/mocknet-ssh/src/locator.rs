//! Finding the device a client connected to.

use std::collections::HashMap;
use std::hash::Hash;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, PoisonError, RwLock};

use crate::endpoint::Endpoint;

/// Maps the local address of a connection to a device, so that session code
/// does not know which addressing mode is active.
pub trait DeviceLocator: Send + Sync + 'static {
    fn locate(&self, local: SocketAddr) -> Option<Arc<Endpoint>>;
    fn insert(&self, address: SocketAddr, endpoint: Arc<Endpoint>);
    fn remove(&self, address: SocketAddr);
}

/// The part of an address that tells devices apart.
pub trait Key: Eq + Hash + Send + Sync + 'static {
    fn of(address: SocketAddr) -> Self;
}

/// Port mode: every device has its own port on one IP address.
impl Key for u16 {
    fn of(address: SocketAddr) -> Self {
        address.port()
    }
}

/// IP mode: every device has its own IP address, all on one port.
impl Key for IpAddr {
    fn of(address: SocketAddr) -> Self {
        address.ip()
    }
}

#[derive(Debug)]
pub struct DeviceMap<K>(RwLock<HashMap<K, Arc<Endpoint>>>);

impl<K> Default for DeviceMap<K> {
    fn default() -> Self {
        Self(RwLock::default())
    }
}

impl<K: Key> DeviceLocator for DeviceMap<K> {
    fn locate(&self, local: SocketAddr) -> Option<Arc<Endpoint>> {
        let devices = self.0.read().unwrap_or_else(PoisonError::into_inner);
        devices.get(&K::of(local)).cloned()
    }

    fn insert(&self, address: SocketAddr, endpoint: Arc<Endpoint>) {
        let mut devices = self.0.write().unwrap_or_else(PoisonError::into_inner);
        devices.insert(K::of(address), endpoint);
    }

    fn remove(&self, address: SocketAddr) {
        let mut devices = self.0.write().unwrap_or_else(PoisonError::into_inner);
        devices.remove(&K::of(address));
    }
}
