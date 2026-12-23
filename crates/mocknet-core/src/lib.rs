//! Profiles, devices, command resolution and output rendering.
//!
//! This crate knows nothing about the network or storage.

mod device;
mod generate;
mod profile;

pub use device::{Credentials, Device, DeviceError, DeviceSpec, Session, Step};
pub use generate::{Pattern, PatternError};
pub use profile::{Profile, ProfileError};
