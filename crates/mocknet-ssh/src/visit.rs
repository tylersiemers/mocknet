//! The faults to inject into one connection.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::{net::SocketAddr, time::Duration};

use mocknet_core::{Dice, Faults};
use tokio_util::sync::CancellationToken;

use crate::endpoint::Endpoint;
use crate::observer::{Fault, FaultKind, Observer};

/// One connection to a device, shared by its login and its channels.
pub struct Visit {
    pub endpoint: Arc<Endpoint>,
    pub observer: Arc<dyn Observer>,
    pub client: SocketAddr,
    dice: Dice,
    /// Commands so far, over all channels.
    commands: AtomicU64,
    login_rejected: AtomicBool,
    dropped: CancellationToken,
}

impl Visit {
    pub fn new(
        endpoint: Arc<Endpoint>,
        observer: Arc<dyn Observer>,
        client: SocketAddr,
        dice: Dice,
    ) -> Self {
        Self {
            endpoint,
            observer,
            client,
            dice,
            commands: AtomicU64::new(0),
            login_rejected: AtomicBool::new(false),
            dropped: CancellationToken::new(),
        }
    }

    /// Whether to turn down credentials that are right.
    pub fn rejects_login(&self) -> bool {
        let rejects = self.dice.rejects_logins(&self.endpoint.faults());
        // Clients try several times, but it is one fault.
        if rejects && !self.login_rejected.swap(true, Relaxed) {
            self.report(FaultKind::LoginRejected);
        }
        rejects
    }

    /// The faults for the next command.
    pub fn next_command(&self) -> CommandFaults {
        CommandFaults {
            faults: self.endpoint.faults(),
            dice: self.dice,
            number: self.commands.fetch_add(1, Relaxed),
        }
    }

    /// Ends the connection without a goodbye.
    pub fn drop_connection(&self) {
        self.report(FaultKind::SessionDropped);
        self.dropped.cancel();
    }

    pub async fn dropped(&self) {
        self.dropped.cancelled().await;
    }

    pub fn report(&self, kind: FaultKind) {
        self.observer.fault(&Fault {
            device: &self.endpoint.device(),
            client: self.client,
            kind,
        });
    }
}

pub struct CommandFaults {
    faults: Faults,
    dice: Dice,
    number: u64,
}

impl CommandFaults {
    pub fn delay(&self) -> Duration {
        self.dice.delay(&self.faults, self.number)
    }

    /// See [`Dice::cut`].
    pub fn cut(&self, length: usize) -> Option<usize> {
        self.dice.cut(&self.faults, self.number, length)
    }
}
