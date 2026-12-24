//! The server under test: starting it and reading its memory use.

use std::io;
use std::path::Path;
use std::process::{Child, Command};

/// A server started by the benchmark, stopped when dropped.
pub struct Running(Child);

impl Running {
    pub fn start(program: &Path, config: &Path) -> io::Result<Self> {
        Command::new(program).arg(config).spawn().map(Self)
    }

    pub fn id(&self) -> u32 {
        self.0.id()
    }

    pub fn has_exited(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Fails only if the server already exited.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Resident memory in MiB. Only Linux reports it this way.
pub fn memory(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib / 1024)
}
