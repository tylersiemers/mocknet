//! How clients tell devices apart: by port or by IP address.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::model::DeviceRecord;

/// A block of IPv4 addresses, written like `10.50.0.0/16`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Network {
    first: Ipv4Addr,
    prefix: u8,
}

impl FromStr for Network {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let parsed = text.split_once('/').and_then(|(address, prefix)| {
            Some((
                address.parse::<Ipv4Addr>().ok()?,
                prefix.parse::<u8>().ok()?,
            ))
        });
        let (first, prefix) = parsed
            .filter(|(_, prefix)| (8..=30).contains(prefix))
            .ok_or_else(|| {
                format!("{text:?} is not an IPv4 network from /8 to /30, such as 10.50.0.0/16")
            })?;
        let network = Self { first, prefix };
        let start = Ipv4Addr::from_bits(first.to_bits() & !network.host_bits());
        if start != first {
            return Err(format!(
                "{text:?} does not start its network; write {start}/{prefix}"
            ));
        }
        Ok(network)
    }
}

impl TryFrom<String> for Network {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Network> for String {
    fn from(network: Network) -> Self {
        network.to_string()
    }
}

impl std::fmt::Display for Network {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.first, self.prefix)
    }
}

impl Network {
    fn host_bits(self) -> u32 {
        u32::MAX >> self.prefix
    }

    /// The addresses for devices: all but the first and the last, which mean
    /// the network itself and broadcast.
    pub fn hosts(self) -> impl Iterator<Item = Ipv4Addr> {
        let first = self.first.to_bits();
        (first + 1..first + self.host_bits()).map(Ipv4Addr::from_bits)
    }

    pub fn has_host(self, address: Ipv4Addr) -> bool {
        let offset = address.to_bits().checked_sub(self.first.to_bits());
        offset.is_some_and(|offset| (1..self.host_bits()).contains(&offset))
    }

    /// Checks that the system treats these addresses as its own.
    pub fn check_route(self) -> Result<(), String> {
        let ends = [
            self.first.to_bits() + 1,
            self.first.to_bits() + self.host_bits() - 1,
        ];
        for address in ends.map(Ipv4Addr::from_bits) {
            TcpListener::bind((address, 0)).map_err(|e| {
                format!(
                    "the addresses of {self} do not lead to this computer ({address}: {e}). Run \
                     `ip route add local {self} dev lo` as root first"
                )
            })?;
        }
        Ok(())
    }
}

/// Which address belongs to which device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Addressing {
    /// Every device has its own port on one IP address.
    Port {
        #[serde(skip)]
        listen: IpAddr,
        /// Where clients find the devices, which is not always where MockNet
        /// listens.
        #[schema(value_type = String)]
        address: IpAddr,
    },
    /// Every device has its own IP address, all on one port.
    Ip {
        #[schema(value_type = String)]
        network: Network,
        port: u16,
    },
}

impl Addressing {
    /// Where MockNet listens for clients of a device.
    pub fn local(&self, device: &DeviceRecord) -> SocketAddr {
        match self {
            Self::Port { listen, .. } => SocketAddr::new(*listen, device.port),
            Self::Ip { .. } => self.public(device),
        }
    }

    /// What to tell clients.
    pub fn public(&self, device: &DeviceRecord) -> SocketAddr {
        match self {
            Self::Port { address, .. } => SocketAddr::new(*address, device.port),
            Self::Ip { port, .. } => {
                // In IP mode every device was given an address.
                let address = device.address.unwrap_or(Ipv4Addr::UNSPECIFIED);
                SocketAddr::new(address.into(), *port)
            }
        }
    }

    pub fn network(&self) -> Option<Network> {
        match self {
            Self::Port { .. } => None,
            Self::Ip { network, .. } => Some(*network),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networks_leave_out_the_first_and_last_address() {
        let network: Network = "192.0.2.8/29".parse().unwrap();
        let hosts: Vec<String> = network.hosts().map(|host| host.to_string()).collect();
        assert_eq!(hosts.len(), 6);
        assert_eq!((&*hosts[0], &*hosts[5]), ("192.0.2.9", "192.0.2.14"));
        let has = |address: &str| network.has_host(address.parse().unwrap());
        assert!(has("192.0.2.9") && has("192.0.2.14"));
        for other in ["192.0.2.7", "192.0.2.8", "192.0.2.15", "192.0.2.16"] {
            assert!(!has(other), "{other}");
        }
        assert_eq!(network.to_string(), "192.0.2.8/29");
    }

    #[test]
    fn mistyped_networks_are_explained() {
        let error = |text: &str| text.parse::<Network>().unwrap_err();
        assert!(error("10.50.1.0/16").contains("write 10.50.0.0/16"));
        for text in ["10.50.0.0", "10.50.0.0/33", "10.50.0.0/31", "x/16", "::/64"] {
            assert!(error(text).contains("IPv4 network"), "{text}");
        }
    }
}
