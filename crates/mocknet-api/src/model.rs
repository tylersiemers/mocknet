//! Devices as they are configured, stored and sent over the API.

use std::collections::{BTreeMap, BTreeSet};

use mocknet_core::{CommandSource, DeviceSpec};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// `accept-any`, or the one username and password that a device accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum Credentials {
    Keyword(CredentialKeyword),
    Password(Password),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CredentialKeyword {
    AcceptAny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Password {
    pub username: String,
    pub password: String,
}

impl Default for Credentials {
    fn default() -> Self {
        Self::Keyword(CredentialKeyword::AcceptAny)
    }
}

impl From<Credentials> for mocknet_core::Credentials {
    fn from(credentials: Credentials) -> Self {
        match credentials {
            Credentials::Keyword(CredentialKeyword::AcceptAny) => Self::AcceptAny,
            Credentials::Password(Password { username, password }) => {
                Self::Password { username, password }
            }
        }
    }
}

fn enabled_by_default() -> bool {
    true
}

/// A device to create.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewDevice {
    /// Fixed for the life of the device: its serial number and host key derive
    /// from it. By default the next ID that was never used.
    pub id: Option<u32>,
    pub hostname: String,
    /// By default the first free port from 20000.
    pub port: Option<u16>,
    pub profile: String,
    /// By default any username is accepted with any password or key.
    #[serde(default)]
    pub credentials: Credentials,
    /// A disabled device refuses connections.
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default)]
    pub tags: BTreeSet<String>,
    /// Replace the profile's variables, or add new ones.
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    /// Take precedence over the profile's commands.
    #[serde(default)]
    pub commands: Vec<CommandSource>,
}

/// Many similar devices with consecutive IDs and ports.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BulkDevices {
    pub count: u32,
    /// Names of profiles with their share of the devices, such as
    /// `{"cisco-ios": 3, "nokia-sros": 1}`.
    pub profiles: BTreeMap<String, u32>,
    /// For example `sw-{site}-{n:05}`. `{n}` is the device ID.
    pub hostname: String,
    /// Values for the other placeholders, such as `{"site": ["ams", "fra"]}`.
    /// They take turns after each round of the profile mix, so that every value
    /// gets the same mix.
    #[serde(default)]
    pub placeholders: BTreeMap<String, Vec<String>>,
    /// By default the next ID that was never used.
    pub first_id: Option<u32>,
    /// By default the first free range from 20000.
    pub first_port: Option<u16>,
    #[serde(default)]
    pub credentials: Credentials,
    #[serde(default)]
    pub tags: BTreeSet<String>,
}

/// Changes to a device. Fields that are left out stay as they are; `tags`,
/// `variables` and `commands` are replaced as a whole.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceUpdate {
    pub hostname: Option<String>,
    pub port: Option<u16>,
    pub profile: Option<String>,
    pub credentials: Option<Credentials>,
    /// Disabling a device drops its sessions.
    pub enabled: Option<bool>,
    pub tags: Option<BTreeSet<String>>,
    pub variables: Option<BTreeMap<String, String>>,
    pub commands: Option<Vec<CommandSource>>,
}

/// A device as stored.
#[derive(Debug, Clone)]
pub struct DeviceRecord {
    pub id: u32,
    pub hostname: String,
    pub port: u16,
    pub profile: String,
    pub enabled: bool,
    pub credentials: Credentials,
    pub tags: BTreeSet<String>,
    pub variables: BTreeMap<String, String>,
    pub commands: Vec<CommandSource>,
}

impl DeviceRecord {
    pub fn new(device: NewDevice, id: u32, port: u16) -> Self {
        Self {
            id,
            hostname: device.hostname,
            port,
            profile: device.profile,
            enabled: device.enabled,
            credentials: device.credentials,
            tags: device.tags,
            variables: device.variables,
            commands: device.commands,
        }
    }

    pub fn updated(&self, update: DeviceUpdate) -> Self {
        let old = self.clone();
        Self {
            id: old.id,
            hostname: update.hostname.unwrap_or(old.hostname),
            port: update.port.unwrap_or(old.port),
            profile: update.profile.unwrap_or(old.profile),
            enabled: update.enabled.unwrap_or(old.enabled),
            credentials: update.credentials.unwrap_or(old.credentials),
            tags: update.tags.unwrap_or(old.tags),
            variables: update.variables.unwrap_or(old.variables),
            commands: update.commands.unwrap_or(old.commands),
        }
    }

    pub fn spec(&self) -> DeviceSpec {
        DeviceSpec {
            id: self.id,
            hostname: self.hostname.clone(),
            credentials: self.credentials.clone().into(),
            variables: self.variables.clone(),
            commands: self.commands.clone(),
        }
    }

    /// Checks what neither the profile nor the other devices decide.
    pub fn check(&self) -> Result<(), String> {
        let word = |text: &str, max: usize| {
            let odd = |c: char| c.is_whitespace() || c.is_control();
            !text.is_empty() && text.len() <= max && !text.contains(odd)
        };
        if !word(&self.hostname, 253) {
            return Err(format!(
                "hostname {:?} must be 1 to 253 characters without spaces",
                self.hostname
            ));
        }
        if self.port == 0 {
            return Err(format!("device {:?}: port 0 cannot be used", self.hostname));
        }
        // The CSV export separates tags with semicolons.
        let bad = |tag: &&String| !word(tag, 64) || tag.contains([',', ';']);
        if let Some(tag) = self.tags.iter().find(bad) {
            return Err(format!(
                "tag {tag:?} must be 1 to 64 characters without spaces, commas or semicolons"
            ));
        }
        Ok(())
    }
}
