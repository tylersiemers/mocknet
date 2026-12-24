//! The `mocknet.yaml` file: how to serve, and what a new database starts with.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use mocknet_api::{Addressing, BulkDevices, Network, NewDevice};
use mocknet_core::{FaultPolicy, ProfileError, ProfileSource};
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
    #[error("ip_mode only works on Linux. Leave it out to give each device a port instead")]
    NotLinux,
    #[error("ip_mode: {0}")]
    NoRoute(String),
    #[error("ip_mode takes the place of `{0}`, so leave that out")]
    Unused(&'static str),
    #[error("max_concurrent_handshakes must be at least 1")]
    NoHandshakes,
}

/// Give every device its own IP address instead of its own port.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IpMode {
    /// The devices' addresses. They must lead to this computer.
    pub network: Network,
    /// The port of every device.
    #[serde(default = "ssh_port")]
    pub port: u16,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub seed: u64,
    /// Where the devices listen in port mode. By default 127.0.0.1.
    pub listen: Option<IpAddr>,
    pub ip_mode: Option<IpMode>,
    /// Address of the devices in exports, if clients cannot use `listen`.
    pub advertise: Option<IpAddr>,
    /// Where the API listens.
    #[serde(default = "default_api")]
    pub api: SocketAddr,
    /// By default the configuration file's path, ending in `.db`. All paths
    /// are relative to the configuration file.
    #[serde(default)]
    pub database: PathBuf,
    /// The built web UI.
    #[serde(default = "default_web")]
    pub web: PathBuf,
    #[serde(default = "default_handshakes")]
    pub max_concurrent_handshakes: usize,

    /// The built-in profiles. They are compared with the database at each start.
    pub profiles: PathBuf,

    // The rest only fills a new database.
    #[serde(default)]
    pub devices: Vec<NewDevice>,
    #[serde(default)]
    pub bulk: Vec<BulkDevices>,
    #[serde(default)]
    pub fault_policies: Vec<FaultPolicy>,
}

fn ssh_port() -> u16 {
    22
}

fn loopback() -> IpAddr {
    Ipv4Addr::LOCALHOST.into()
}

fn default_api() -> SocketAddr {
    SocketAddr::new(loopback(), 8080)
}

fn default_web() -> PathBuf {
    "web/out".into()
}

fn default_handshakes() -> usize {
    256
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let config = serde_saphyr::from_str(&read(path)?);
        let mut config: Self = config.map_err(|e| ConfigError::Yaml {
            path: path.to_owned(),
            message: e.to_string(),
        })?;
        if config.max_concurrent_handshakes == 0 {
            return Err(ConfigError::NoHandshakes);
        }
        let folder = path.parent().unwrap_or(Path::new(""));
        config.profiles = folder.join(&config.profiles);
        config.web = folder.join(&config.web);
        config.database = if config.database.as_os_str().is_empty() {
            path.with_extension("db")
        } else {
            folder.join(&config.database)
        };
        Ok(config)
    }

    /// How clients reach the devices. Checks what IP mode needs.
    pub fn addressing(&self) -> Result<Addressing, ConfigError> {
        let Some(IpMode { network, port }) = self.ip_mode else {
            let listen = self.listen.unwrap_or(loopback());
            let shown = if listen.is_unspecified() {
                loopback()
            } else {
                listen
            };
            let address = self.advertise.unwrap_or(shown);
            return Ok(Addressing::Port { listen, address });
        };
        if self.listen.is_some() {
            return Err(ConfigError::Unused("listen"));
        }
        if self.advertise.is_some() {
            return Err(ConfigError::Unused("advertise"));
        }
        if !cfg!(target_os = "linux") {
            return Err(ConfigError::NotLinux);
        }
        network.check_route().map_err(ConfigError::NoRoute)?;
        Ok(Addressing::Ip { network, port })
    }

    /// Every profile in the profiles folder, with its YAML.
    pub fn read_profiles(&self) -> Result<Vec<(ProfileSource, String)>, ConfigError> {
        let read_error = |source| ConfigError::Read {
            path: self.profiles.clone(),
            source,
        };
        let mut names = HashSet::new();
        let mut profiles = Vec::new();
        for entry in std::fs::read_dir(&self.profiles).map_err(read_error)? {
            let path = entry.map_err(read_error)?.path();
            if path.extension().is_some_and(|ending| ending == "yaml") {
                let yaml = read(&path)?;
                let source = ProfileSource::from_yaml(&yaml).and_then(|source| {
                    let name = source.name().to_owned();
                    match names.insert(name.clone()) {
                        true => Ok(source),
                        false => Err(ProfileError::DuplicateName(name)),
                    }
                });
                let source = source.map_err(|source| ConfigError::ProfileFile { path, source })?;
                profiles.push((source, yaml));
            }
        }
        Ok(profiles)
    }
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
    fn example_configs_load_and_stay_on_loopback() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (name, devices, bulk) in [("mocknet", 4, 0), ("mocknet-10k", 0, 1)] {
            let config = Config::load(&root.join(name).with_extension("yaml")).unwrap();
            assert_eq!((config.devices.len(), config.bulk.len()), (devices, bulk));
            let Ok(Addressing::Port { listen, .. }) = config.addressing() else {
                panic!("{name} is not in port mode");
            };
            assert!(listen.is_loopback() && config.api.ip().is_loopback());
            assert_eq!(config.database, root.join(name).with_extension("db"));
            assert_eq!(config.read_profiles().unwrap().len(), 4);
        }
    }

    #[test]
    fn exports_never_contain_a_wildcard_address() {
        let config = |extra: &str| -> Config {
            serde_saphyr::from_str(&format!("{{ seed: 1, profiles: p, {extra} }}")).unwrap()
        };
        let address = |extra: &str| match config(extra).addressing() {
            Ok(Addressing::Port { address, .. }) => address.to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(address("listen: 0.0.0.0"), "127.0.0.1");
        assert_eq!(address("listen: 192.0.2.1"), "192.0.2.1");
        let both = "listen: 0.0.0.0, advertise: 192.0.2.7";
        assert_eq!(address(both), "192.0.2.7");
    }

    #[test]
    fn ip_mode_is_checked() {
        let config = |extra: &str| {
            let yaml = format!("{{ seed: 1, profiles: p, {extra} }}");
            serde_saphyr::from_str::<Config>(&yaml)
        };
        let error = |extra: &str| config(extra).unwrap().addressing().unwrap_err();
        assert!(config("ip_mode: { network: 192.0.2.1/24 }").is_err());
        let unused = error("ip_mode: { network: 192.0.2.0/24 }, listen: 127.0.0.1");
        assert!(unused.to_string().contains("listen"), "{unused}");
        if cfg!(target_os = "linux") {
            // Addresses for documentation, so never this computer's.
            let error = error("ip_mode: { network: 203.0.113.0/24 }").to_string();
            let fix = "ip route add local 203.0.113.0/24 dev lo";
            assert!(error.contains(fix), "{error}");
        }
    }
}
