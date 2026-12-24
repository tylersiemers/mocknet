//! The limit on open files, which also limits listeners and sessions.

use std::io;

use tracing::warn;

/// For the runtime, the log, the database, API clients and so on.
const RESERVE: u64 = 64;

#[derive(Debug, thiserror::Error)]
#[error(
    "the open file limit is {limit}, but {devices} devices need at least {} just to listen. {}",
    minimum(*devices),
    advice(recommended(*devices))
)]
pub struct TooManyDevices {
    limit: u64,
    devices: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct FileLimit(u64);

impl FileLimit {
    /// Raises the limit as far as the system lets us.
    pub fn raise() -> io::Result<Self> {
        rlimit::increase_nofile_limit(u64::MAX).map(Self)
    }

    /// Checks that every device can listen.
    pub fn check(self, devices: usize) -> Result<(), TooManyDevices> {
        let (limit, devices) = (self.0, devices as u64);
        if limit < minimum(devices) {
            return Err(TooManyDevices { limit, devices });
        }
        Ok(())
    }

    /// Warns if there is no room for a session on every device.
    pub fn warn_if_tight(self, devices: usize) {
        let (limit, devices) = (self.0, devices as u64);
        if limit < recommended(devices) {
            let room = limit.saturating_sub(minimum(devices));
            warn_about(limit, room, devices, recommended(devices));
        }
    }

    /// The same for IP mode, where the devices share one listener.
    pub fn warn_if_tight_for_sessions(self, devices: usize) {
        let (limit, devices) = (self.0, devices as u64);
        if limit < devices + RESERVE {
            warn_about(
                limit,
                limit.saturating_sub(RESERVE),
                devices,
                devices + RESERVE,
            );
        }
    }
}

fn warn_about(limit: u64, room: u64, devices: u64, wanted: u64) {
    warn!(
        "the open file limit is {limit}, which leaves room for about {room} sessions on \
         {devices} devices. {}",
        advice(wanted)
    );
}

fn minimum(devices: u64) -> u64 {
    devices + RESERVE
}

fn recommended(devices: u64) -> u64 {
    2 * devices + RESERVE
}

fn advice(wanted: u64) -> String {
    format!(
        "For one session per device, raise it to at least {wanted}: run `ulimit -n {wanted}` as \
         root before starting MockNet, set `LimitNOFILE={wanted}` in a systemd unit, or pass \
         `--ulimit nofile={wanted}` to Docker"
    )
}
