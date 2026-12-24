//! Profiles, devices, command resolution and output rendering.
//!
//! This crate knows nothing about the network or storage.

mod commands;
mod contribution;
mod device;
mod faults;
mod filter;
mod generate;
mod hostname;
mod matcher;
mod merge;
mod pager;
mod profile;
mod session;
mod template;

pub use commands::CommandSource;
pub use contribution::{check_contribution, check_update};
pub use device::{Credentials, Device, DeviceError, DeviceSpec, LiveDevice};
pub use faults::{
    Admission, Delay, Dice, EffectiveFaults, FaultPolicy, Faults, SlowOutput, effective_faults,
};
pub use filter::Filter;
pub use generate::{Pattern, PatternError};
pub use hostname::{HostnameError, HostnamePattern};
pub use matcher::{PatternSource, normalize};
pub use merge::{Merged, Similarity, compare_profiles, merge_profiles};
pub use pager::{Key, Pager};
pub use profile::{Profile, ProfileError, ProfileSource, check_fleet, compile_all};
pub use session::{Origin, Reply, Session, Step};
pub use template::TemplateError;
