//! Expanding a bulk request into single devices.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

use mocknet_core::{HostnameError, HostnamePattern};

use crate::model::{BulkDevices, NewDevice};

#[derive(Debug, thiserror::Error)]
pub enum BulkError {
    #[error("bulk devices {0:?}: count must be at least 1")]
    NoDevices(String),
    #[error("bulk devices {0:?}: name at least one profile, each with a share of at least 1")]
    NoProfile(String),
    #[error(
        "bulk devices {0:?} run past the last port, 65535, the last address or the last device ID"
    )]
    Range(String),
    #[error(transparent)]
    Hostname(#[from] HostnameError),
}

pub fn expand(
    bulk: BulkDevices,
    first_id: u32,
    first_port: u16,
    first_address: Option<Ipv4Addr>,
) -> Result<Vec<NewDevice>, BulkError> {
    if bulk.count == 0 {
        return Err(BulkError::NoDevices(bulk.hostname));
    }
    let hostname = HostnamePattern::parse(&bulk.hostname, &bulk.placeholders)?;
    // Shares of 60 and 40 mean the same as 3 and 2, but mix better.
    let divisor = bulk.profiles.values().fold(0, |a, b| gcd(a, *b));
    if divisor == 0 || bulk.profiles.values().any(|share| *share == 0) {
        return Err(BulkError::NoProfile(bulk.hostname));
    }
    let shares: Vec<(&String, u64)> = bulk
        .profiles
        .iter()
        .map(|(name, share)| (name, u64::from(share / divisor)))
        .collect();
    // One round of the mix has each profile as often as its share.
    let round: u64 = shares.iter().map(|(_, share)| share).sum();

    let range = || BulkError::Range(bulk.hostname.clone());
    let last_port = u32::from(first_port).checked_add(bulk.count - 1);
    if last_port.is_none_or(|port| port > u32::from(u16::MAX)) {
        return Err(range());
    }
    let mut devices = Vec::new();
    for (i, port) in (0..bulk.count).zip(first_port..=u16::MAX) {
        let id = first_id.checked_add(i).ok_or_else(range)?;
        let address = match first_address.map(Ipv4Addr::to_bits) {
            Some(first) => Some(Ipv4Addr::from_bits(first.checked_add(i).ok_or_else(range)?)),
            None => None,
        };
        let mut position = u64::from(i) % round;
        let profile = shares.iter().find(|(_, share)| {
            let found = position < *share;
            position = position.saturating_sub(*share);
            found
        });
        let Some((profile, _)) = profile else {
            return Err(BulkError::NoProfile(bulk.hostname.clone()));
        };
        devices.push(NewDevice {
            id: Some(id),
            hostname: hostname.hostname(id, (u64::from(i) / round) as usize),
            port: Some(port),
            address,
            profile: (*profile).clone(),
            credentials: bulk.credentials.clone(),
            enabled: true,
            tags: bulk.tags.clone(),
            variables: BTreeMap::new(),
            commands: Vec::new(),
        });
    }
    Ok(devices)
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bulk(yaml: &str) -> Result<Vec<NewDevice>, BulkError> {
        let bulk: BulkDevices = serde_saphyr::from_str(&format!("{{ {yaml} }}")).unwrap();
        let (id, port) = (bulk.first_id.unwrap_or(1), bulk.first_port.unwrap_or(20000));
        {
            let address = bulk.first_address;
            expand(bulk, id, port, address)
        }
    }

    #[test]
    fn devices_follow_the_pattern_and_the_mix() {
        let devices = bulk(
            "count: 8, first_id: 5, first_port: 30000, hostname: 'r-{n:03}', profiles: { a: 60, b: 20 }",
        )
        .unwrap();
        let mix: String = devices.iter().map(|d| d.profile.as_str()).collect();
        assert_eq!(mix, "aaabaaab");
        let last = &devices[7];
        assert_eq!(
            (last.id, last.port, last.hostname.as_str()),
            (Some(12), Some(30007), "r-012")
        );
    }

    #[test]
    fn every_site_gets_the_same_mix() {
        let devices = bulk(
            "count: 8, hostname: '{site}{n}', placeholders: { site: [x, y] }, profiles: { a: 1, b: 1 }",
        )
        .unwrap();
        let of = |site: &str, profile: &str| {
            let both = |d: &&NewDevice| d.hostname.starts_with(site) && d.profile == profile;
            devices.iter().filter(both).count()
        };
        assert_eq!(
            [of("x", "a"), of("x", "b"), of("y", "a"), of("y", "b")],
            [2; 4]
        );
    }

    #[test]
    fn the_last_port_can_be_used() {
        let devices = bulk("count: 2, first_port: 65534, hostname: 'r{n}', profiles: { a: 1 }");
        assert_eq!(devices.unwrap()[1].port, Some(65535));
    }

    #[test]
    fn impossible_requests_are_rejected() {
        for (yaml, expected) in [
            (
                "count: 3, first_port: 65534, hostname: 'r{n}', profiles: { a: 1 }",
                "run past",
            ),
            (
                "count: 4294967295, hostname: 'r{n}', profiles: { a: 1 }",
                "run past",
            ),
            (
                "count: 2, first_id: 4294967295, hostname: 'r{n}', profiles: { a: 1 }",
                "run past",
            ),
            ("count: 0, hostname: 'r{n}', profiles: { a: 1 }", "count"),
            (
                "count: 1, hostname: 'r{n}', profiles: {}",
                "at least one profile",
            ),
            (
                "count: 1, hostname: 'r{n}', profiles: { a: 1, b: 0 }",
                "at least one profile",
            ),
            (
                "count: 1, hostname: 'r{site}{n}', profiles: { a: 1 }",
                "{site}",
            ),
        ] {
            let message = bulk(yaml).unwrap_err().to_string();
            assert!(message.contains(expected), "{yaml}: {message}");
        }
    }
}
