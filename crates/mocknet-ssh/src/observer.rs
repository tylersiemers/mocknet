//! Reports of what clients do, for metrics and live events.

use std::net::SocketAddr;
use std::time::Duration;

use mocknet_core::{Device, Origin};

/// One attempt to log in, or the session that followed from it.
pub struct Login<'a> {
    pub device: &'a Device,
    /// As the client sent it, so of any length.
    pub username: &'a str,
    pub client: SocketAddr,
}

pub struct Command<'a> {
    pub device: &'a Device,
    /// As the client sent it.
    pub line: &'a str,
    /// The level it was resolved from.
    pub origin: &'a Origin,
    /// Whether the client was shown the unknown-command error. Modes that accept
    /// anything silently show none.
    pub unmatched: bool,
    /// From reading the command until the connection took the answer, injected
    /// delays included.
    pub elapsed: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultKind {
    ConnectionRefused,
    ConnectionHung,
    LoginRejected,
    SessionDropped,
    SessionLimit,
}

/// A fault that was injected into a connection.
pub struct Fault<'a> {
    pub device: &'a Device,
    pub client: SocketAddr,
    pub kind: FaultKind,
}

/// Called from the tasks that serve clients, so it must return quickly.
pub trait Observer: Send + Sync + 'static {
    fn connected(&self);
    fn disconnected(&self);
    fn logged_in(&self, login: &Login<'_>);
    fn login_failed(&self, login: &Login<'_>);
    /// Follows every `logged_in`.
    fn logged_out(&self, login: &Login<'_>);
    fn command(&self, command: &Command<'_>);
    fn fault(&self, fault: &Fault<'_>);
}
