//! Finding the device a client connected to.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use mocknet_core::Device;

/// Maps the local address of a connection to a device, so that session code
/// does not know which addressing mode is active.
pub trait DeviceLocator: Send + Sync + 'static {
    fn locate(&self, local: SocketAddr) -> Option<Arc<Device>>;
}

/// Port mode: every device has its own port on one IP address.
#[derive(Debug, Default)]
pub struct PortMap(HashMap<u16, Arc<Device>>);

impl PortMap {
    pub fn new(devices: impl IntoIterator<Item = (u16, Arc<Device>)>) -> Self {
        Self(devices.into_iter().collect())
    }
}

impl DeviceLocator for PortMap {
    fn locate(&self, local: SocketAddr) -> Option<Arc<Device>> {
        self.0.get(&local.port()).cloned()
    }
}
