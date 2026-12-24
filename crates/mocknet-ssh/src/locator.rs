//! Finding the device a client connected to.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, PoisonError, RwLock};

use crate::endpoint::Endpoint;

/// Maps the local address of a connection to a device, so that session code
/// does not know which addressing mode is active.
pub trait DeviceLocator: Send + Sync + 'static {
    fn locate(&self, local: SocketAddr) -> Option<Arc<Endpoint>>;
}

/// Port mode: every device has its own port on one IP address.
#[derive(Debug, Default)]
pub struct PortMap(RwLock<HashMap<u16, Arc<Endpoint>>>);

impl PortMap {
    pub fn insert(&self, port: u16, endpoint: Arc<Endpoint>) {
        let mut ports = self.0.write().unwrap_or_else(PoisonError::into_inner);
        ports.insert(port, endpoint);
    }

    pub fn remove(&self, port: u16) {
        let mut ports = self.0.write().unwrap_or_else(PoisonError::into_inner);
        ports.remove(&port);
    }
}

impl DeviceLocator for PortMap {
    fn locate(&self, local: SocketAddr) -> Option<Arc<Endpoint>> {
        let ports = self.0.read().unwrap_or_else(PoisonError::into_inner);
        ports.get(&local.port()).cloned()
    }
}
