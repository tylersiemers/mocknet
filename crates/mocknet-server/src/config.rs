//! The `mocknet.yaml` file. The API and database replace it in milestone 4.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mocknet_core::{Credentials, Device, DeviceError, DeviceSpec, Profile, ProfileError};
use serde::Deserialize;
use tracing::warn;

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
    Profile { path: PathBuf, source: ProfileError },
    #[error("device {hostname:?} uses profile {profile:?}, which is not in the profiles folder")]
    UnknownProfile { hostname: String, profile: String },
    #[error("two devices share {0}")]
    Duplicate(String),
    #[error("two profile files define {0:?}")]
    DuplicateProfile(String),
    #[error("no devices are defined")]
    NoDevices,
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
    devices: Vec<RawDevice>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDevice {
    id: u32,
    hostname: String,
    port: u16,
    profile: String,
    credentials: RawCredentials,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawCredentials {
    Keyword(CredentialKeyword),
    Password(RawPassword),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum CredentialKeyword {
    AcceptAny,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPassword {
    username: String,
    password: String,
}

fn loopback() -> IpAddr {
    Ipv4Addr::LOCALHOST.into()
}

/// The fleet described by a configuration file.
#[derive(Debug)]
pub struct Fleet {
    pub seed: u64,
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

        let mut seen = HashSet::new();
        let mut devices = Vec::new();
        for device in raw.devices {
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
            };
            let address = SocketAddr::new(raw.listen, device.port);
            let device = Device::new(raw.seed, spec, Arc::clone(profile))?;
            devices.push((address, Arc::new(device)));
        }
        if devices.is_empty() {
            return Err(ConfigError::NoDevices);
        }
        Ok(Self {
            seed: raw.seed,
            devices,
        })
    }
}

fn load_profiles(folder: &Path) -> Result<HashMap<String, Arc<Profile>>, ConfigError> {
    let read_error = |source| ConfigError::Read {
        path: folder.to_owned(),
        source,
    };
    let mut profiles = HashMap::new();
    for entry in std::fs::read_dir(folder).map_err(read_error)? {
        let path = entry.map_err(read_error)?.path();
        if path.extension().is_none_or(|extension| extension != "yaml") {
            continue;
        }
        let profile = Profile::from_yaml(&read(&path)?)
            .map_err(|source| ConfigError::Profile { path, source })?;
        if !profile.ignored_settings().is_empty() {
            warn!(
                profile = profile.name(),
                settings = profile.ignored_settings().join(", "),
                "these profile settings have no effect yet"
            );
        }
        let name = profile.name().to_owned();
        if profiles.insert(name.clone(), Arc::new(profile)).is_some() {
            return Err(ConfigError::DuplicateProfile(name));
        }
    }
    Ok(profiles)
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
    fn example_config_loads_one_loopback_device() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fleet = Fleet::load(&root.join("mocknet.yaml")).unwrap();
        assert_eq!(fleet.devices.len(), 1);
        assert_eq!(fleet.devices[0].0, "127.0.0.1:20000".parse().unwrap());
    }
}
