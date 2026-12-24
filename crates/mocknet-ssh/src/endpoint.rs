//! A device as clients reach it.

use std::sync::Arc;

use mocknet_core::{Device, LiveDevice};
use tokio_util::sync::CancellationToken;

/// A device together with its open connections.
#[derive(Debug)]
pub struct Endpoint {
    device: Arc<LiveDevice>,
    closed: CancellationToken,
}

impl Endpoint {
    pub fn new(device: Arc<Device>) -> Self {
        Self {
            device: Arc::new(LiveDevice::new(device)),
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
}
