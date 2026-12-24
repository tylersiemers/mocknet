//! The `mocknet.yaml` file. The API and database replace it in milestone 4.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mocknet_core::{
    CommandSource, Credentials, Device, DeviceError, DeviceSpec, HostnameError, HostnamePattern,
    Profile, ProfileError, ProfileSource, check_fleet, compile_all,
};
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{}: {message}", path.display())]
    Yaml { path: PathBuf, message: String },
    #[error("{}: {source}", path.display())]
    ProfileFile { path: PathBuf, source: ProfileError },
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error("device {hostname:?} uses profile {profile:?}, which is not in the profiles folder")]
    UnknownProfile { hostname: String, profile: String },
    #[error("two devices share {0}")]
    Duplicate(String),
    #[error("no devices are defined")]
    NoDevices,
    #[error("bulk devices {0:?} name no profile")]
    NoBulkProfile(String),
    #[error("bulk devices {0:?} run past the last port, 65535, or the last device ID")]
    BulkRange(String),
    #[error("max_concurrent_handshakes must be at least 1")]
    NoHandshakes,
    #[error(transparent)]
    Hostname(#[from] HostnameError),
    #[error(transparent)]
    Device(#[from] DeviceError),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    seed: u64,
    #[serde(default = "loopback")]
    listen: IpAddr,
    /// Relative to the configuration file.
    profiles: PathBuf,
    #[serde(default = "default_handshakes")]
    max_concurrent_handshakes: usize,
    #[serde(default)]
    devices: Vec<RawDevice>,
    #[serde(default)]
    bulk: Vec<RawBulk>,
}

/// Many similar devices with consecutive IDs and ports.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBulk {
    count: NonZeroU32,
    first_id: u32,
    first_port: u16,
    /// For example `sw-lab-{n:05}`, where `{n}` is the device ID.
    hostname: String,
    /// Profile names with their share of the devices.
    profiles: BTreeMap<String, NonZeroU32>,
    credentials: RawCredentials,
}

impl RawBulk {
    fn expand(self) -> Result<Vec<RawDevice>, ConfigError> {
        let hostname = HostnamePattern::parse(&self.hostname)?;
        // One round of the mix: each profile as often as its share.
        let shares: Vec<(&String, u64)> = self
            .profiles
            .iter()
            .map(|(name, share)| (name, u64::from(share.get())))
            .collect();
        let round: u64 = shares.iter().map(|(_, share)| share).sum();
        if round == 0 {
            return Err(ConfigError::NoBulkProfile(self.hostname));
        }
        let mut devices = Vec::new();
        for i in 0..self.count.get() {
            let id = self.first_id.checked_add(i);
            let port = u32::from(self.first_port).checked_add(i);
            let (Some(id), Some(port)) = (id, port.and_then(|port| u16::try_from(port).ok()))
            else {
                return Err(ConfigError::BulkRange(self.hostname));
            };
            let mut position = u64::from(i) % round;
            let profile = shares.iter().find(|(_, share)| {
                let found = position < *share;
                position = position.saturating_sub(*share);
                found
            });
            let Some((profile, _)) = profile else {
                return Err(ConfigError::NoBulkProfile(self.hostname));
            };
            devices.push(RawDevice {
                id,
                hostname: hostname.hostname(id),
                port,
                profile: (*profile).clone(),
                credentials: self.credentials.clone(),
                variables: BTreeMap::new(),
                commands: Vec::new(),
            });
        }
        Ok(devices)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDevice {
    id: u32,
    hostname: String,
    port: u16,
    profile: String,
    credentials: RawCredentials,
    #[serde(default)]
    variables: BTreeMap<String, String>,
    #[serde(default)]
    commands: Vec<CommandSource>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum RawCredentials {
    Keyword(CredentialKeyword),
    Password(RawPassword),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum CredentialKeyword {
    AcceptAny,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPassword {
    username: String,
    password: String,
}

fn default_handshakes() -> usize {
    256
}

fn loopback() -> IpAddr {
    Ipv4Addr::LOCALHOST.into()
}

/// The fleet described by a configuration file.
#[derive(Debug)]
pub struct Fleet {
    pub seed: u64,
    pub max_concurrent_handshakes: usize,
    pub devices: Vec<(SocketAddr, Arc<Device>)>,
}

impl Fleet {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let raw: RawConfig =
            serde_saphyr::from_str(&read(path)?).map_err(|e| ConfigError::Yaml {
                path: path.to_owned(),
                message: e.to_string(),
            })?;
        let folder = path.parent().unwrap_or(Path::new("")).join(&raw.profiles);
        let profiles = load_profiles(&folder)?;

        if raw.max_concurrent_handshakes == 0 {
            return Err(ConfigError::NoHandshakes);
        }

        let mut raw_devices = raw.devices;
        for bulk in raw.bulk {
            raw_devices.extend(bulk.expand()?);
        }

        let mut seen = HashSet::new();
        let mut devices = Vec::new();
        for device in raw_devices {
            for key in [
                format!("ID {}", device.id),
                format!("port {}", device.port),
                format!("hostname {:?}", device.hostname),
            ] {
                if !seen.insert(key.clone()) {
                    return Err(ConfigError::Duplicate(key));
                }
            }
            let profile =
                profiles
                    .get(&device.profile)
                    .ok_or_else(|| ConfigError::UnknownProfile {
                        hostname: device.hostname.clone(),
                        profile: device.profile.clone(),
                    })?;
            let spec = DeviceSpec {
                id: device.id,
                hostname: device.hostname,
                credentials: match device.credentials {
                    RawCredentials::Keyword(CredentialKeyword::AcceptAny) => Credentials::AcceptAny,
                    RawCredentials::Password(RawPassword { username, password }) => {
                        Credentials::Password { username, password }
                    }
                },
                variables: device.variables,
                commands: device.commands,
            };
            let address = SocketAddr::new(raw.listen, device.port);
            let device = Device::new(raw.seed, spec, Arc::clone(profile))?;
            devices.push((address, Arc::new(device)));
        }
        if devices.is_empty() {
            return Err(ConfigError::NoDevices);
        }
        check_fleet(devices.iter().map(|(_, device)| device.profile()))?;
        Ok(Self {
            seed: raw.seed,
            max_concurrent_handshakes: raw.max_concurrent_handshakes,
            devices,
        })
    }
}

fn load_profiles(folder: &Path) -> Result<HashMap<String, Arc<Profile>>, ConfigError> {
    let read_error = |source| ConfigError::Read {
        path: folder.to_owned(),
        source,
    };
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(read_error)? {
        let path = entry.map_err(read_error)?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "yaml")
        {
            let source = ProfileSource::from_yaml(&read(&path)?)
                .map_err(|source| ConfigError::ProfileFile { path, source })?;
            sources.push(source);
        }
    }
    Ok(compile_all(sources)?)
}

fn read(path: &Path) -> Result<String, ConfigError> {
    std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_loads_loopback_devices() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fleet = Fleet::load(&root.join("mocknet.yaml")).unwrap();
        assert_eq!(fleet.devices.len(), 4);
        assert_eq!(fleet.devices[0].0, "127.0.0.1:20000".parse().unwrap());
    }

    fn bulk(yaml: &str) -> Result<Vec<RawDevice>, ConfigError> {
        let yaml = format!("{{ credentials: accept-any, {yaml} }}");
        serde_saphyr::from_str::<RawBulk>(&yaml).unwrap().expand()
    }

    #[test]
    fn large_fleet_loads_with_unique_serial_numbers() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fleet = Fleet::load(&root.join("mocknet-10k.yaml")).unwrap();
        assert_eq!(fleet.devices.len(), 10_000);
        assert_eq!(fleet.devices[9_999].0, "127.0.0.1:29999".parse().unwrap());

        let mut serials = HashSet::new();
        for (_, device) in &fleet.devices {
            let Some(serial) = device.variable("serial") else {
                panic!("{} has no serial number", device.hostname());
            };
            assert!(serials.insert(serial));
        }
    }

    #[test]
    fn bulk_devices_follow_the_pattern_and_the_mix() {
        let devices = bulk(
            "count: 8, first_id: 5, first_port: 30000, hostname: 'r-{n:03}', profiles: { a: 3, b: 1 }",
        )
        .unwrap();
        let mix: String = devices.iter().map(|d| d.profile.as_str()).collect();
        assert_eq!(mix, "aaabaaab");
        let last = &devices[7];
        assert_eq!(
            (last.id, last.port, last.hostname.as_str()),
            (12, 30007, "r-012")
        );
    }

    #[test]
    fn impossible_bulk_devices_are_rejected() {
        let too_far =
            "count: 10, first_id: 1, first_port: 65530, hostname: 'r{n}', profiles: { a: 1 }";
        assert!(matches!(bulk(too_far), Err(ConfigError::BulkRange(_))));
        let no_profile = "count: 1, first_id: 1, first_port: 1, hostname: 'r{n}', profiles: {}";
        assert!(matches!(
            bulk(no_profile),
            Err(ConfigError::NoBulkProfile(_))
        ));
    }
}
