//! The `mocknet.yaml` file. The API and database replace it in milestone 4.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mocknet_core::{
    CommandSource, Credentials, Device, DeviceError, DeviceSpec, Profile, ProfileError,
    ProfileSource, check_fleet, compile_all,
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
    #[serde(default)]
    variables: BTreeMap<String, String>,
    #[serde(default)]
    commands: Vec<CommandSource>,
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
}
