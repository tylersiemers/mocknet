//! The `mocknet.yaml` file: how to serve, and what a new database starts with.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use mocknet_api::{BulkDevices, NewDevice};
use mocknet_core::{ProfileError, ProfileSource};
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
    #[error("max_concurrent_handshakes must be at least 1")]
    NoHandshakes,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub seed: u64,
    /// Where the devices listen.
    #[serde(default = "loopback")]
    pub listen: IpAddr,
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

    // The rest only fills a new database.
    pub profiles: PathBuf,
    #[serde(default)]
    pub devices: Vec<NewDevice>,
    #[serde(default)]
    pub bulk: Vec<BulkDevices>,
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

    /// The address to give to clients.
    pub fn advertised(&self) -> IpAddr {
        let listen = if self.listen.is_unspecified() {
            loopback()
        } else {
            self.listen
        };
        self.advertise.unwrap_or(listen)
    }

    /// Every profile in the profiles folder, with its YAML.
    pub fn read_profiles(&self) -> Result<Vec<(ProfileSource, String)>, ConfigError> {
        let read_error = |source| ConfigError::Read {
            path: self.profiles.clone(),
            source,
        };
        let mut profiles = Vec::new();
        for entry in std::fs::read_dir(&self.profiles).map_err(read_error)? {
            let path = entry.map_err(read_error)?.path();
            if path.extension().is_some_and(|ending| ending == "yaml") {
                let yaml = read(&path)?;
                let source = ProfileSource::from_yaml(&yaml)
                    .map_err(|source| ConfigError::ProfileFile { path, source })?;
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
            assert!(config.listen.is_loopback() && config.api.ip().is_loopback());
            assert_eq!(config.database, root.join(name).with_extension("db"));
            assert_eq!(config.read_profiles().unwrap().len(), 4);
        }
    }

    #[test]
    fn exports_never_contain_a_wildcard_address() {
        let config = |extra: &str| -> Config {
            serde_saphyr::from_str(&format!("{{ seed: 1, profiles: p, {extra} }}")).unwrap()
        };
        let address = |extra: &str| config(extra).advertised().to_string();
        assert_eq!(address("listen: 0.0.0.0"), "127.0.0.1");
        assert_eq!(address("listen: 192.0.2.1"), "192.0.2.1");
        let both = "listen: 0.0.0.0, advertise: 192.0.2.7";
        assert_eq!(address(both), "192.0.2.7");
    }
}
