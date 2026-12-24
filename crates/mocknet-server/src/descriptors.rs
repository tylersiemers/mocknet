//! The limit on open files, which also limits listeners and sessions.

use std::io;

use tracing::warn;

/// For the runtime, the log and so on.
const RESERVE: u64 = 64;

#[derive(Debug, thiserror::Error)]
pub enum DescriptorError {
    #[error("cannot read or raise the open file limit: {0}")]
    Limit(#[from] io::Error),
    #[error(
        "the open file limit is {limit}, but {devices} devices need at least {} just to listen. {}",
        minimum(*devices),
        advice(*devices)
    )]
    TooLow { limit: u64, devices: u64 },
}

/// Raises the limit as far as the system lets us, then checks that it is
/// enough for every device to listen and, ideally, to hold one session.
pub fn prepare(devices: usize) -> Result<(), DescriptorError> {
    let devices = devices as u64;
    let limit = rlimit::increase_nofile_limit(u64::MAX)?;
    if limit < minimum(devices) {
        return Err(DescriptorError::TooLow { limit, devices });
    }
    if limit < recommended(devices) {
        warn!(
            "the open file limit is {limit}, which leaves room for about {} sessions on {devices} \
             devices. {}",
            limit - minimum(devices),
            advice(devices)
        );
    }
    Ok(())
}

fn minimum(devices: u64) -> u64 {
    devices + RESERVE
}

fn recommended(devices: u64) -> u64 {
    2 * devices + RESERVE
}

fn advice(devices: u64) -> String {
    let wanted = recommended(devices);
    format!(
        "For one session per device, raise it to at least {wanted}: run `ulimit -n {wanted}` as \
         root before starting MockNet, set `LimitNOFILE={wanted}` in a systemd unit, or pass \
         `--ulimit nofile={wanted}` to Docker"
    )
}
