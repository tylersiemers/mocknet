//! Faults and latency: what a policy can set, how policies combine on one
//! device, and the random choices, which a seed makes repeatable.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

/// Longer than this, clients have given up and MockNet closes idle sessions.
const MAX_DELAY_MS: u32 = 300_000;
const MAX_INTERVAL_MS: u32 = 60_000;

/// Time to wait before answering a command. Equal values make it fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Delay {
    pub min_ms: u32,
    pub max_ms: u32,
}

/// Output in small pieces with a pause between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SlowOutput {
    pub chunk_bytes: u32,
    /// 0 turns slow output off.
    pub interval_ms: u32,
}

/// Faults to inject. What is left out is not decided here. Rates are shares
/// from 0 to 1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Faults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<Delay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slow_output: Option<SlowOutput>,
    /// Share of connections on which every login is rejected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_failure_rate: Option<f64>,
    /// Share of connections that are refused. With 1, the port is closed. With
    /// less, or in IP mode, connections are reset as soon as they are made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refuse_rate: Option<f64>,
    /// Share of connections that are accepted and then never answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hang_rate: Option<f64>,
    /// Share of commands during whose output the connection is dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_rate: Option<f64>,
    /// Connections that one device serves at once. 0 means any number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_sessions: Option<u32>,
}

impl Faults {
    /// Takes over what `other` decides and this does not. Returns the names of
    /// those settings.
    fn fill_from(&mut self, other: &Self) -> Vec<&'static str> {
        fn fill<T: Copy>(
            mine: &mut Option<T>,
            other: Option<T>,
            name: &'static str,
            taken: &mut Vec<&'static str>,
        ) {
            if mine.is_none() && other.is_some() {
                *mine = other;
                taken.push(name);
            }
        }
        let mut taken = Vec::new();
        fill(&mut self.delay, other.delay, "delay", &mut taken);
        fill(
            &mut self.slow_output,
            other.slow_output,
            "slow_output",
            &mut taken,
        );
        fill(
            &mut self.auth_failure_rate,
            other.auth_failure_rate,
            "auth_failure_rate",
            &mut taken,
        );
        fill(
            &mut self.refuse_rate,
            other.refuse_rate,
            "refuse_rate",
            &mut taken,
        );
        fill(
            &mut self.hang_rate,
            other.hang_rate,
            "hang_rate",
            &mut taken,
        );
        fill(
            &mut self.drop_rate,
            other.drop_rate,
            "drop_rate",
            &mut taken,
        );
        fill(
            &mut self.max_sessions,
            other.max_sessions,
            "max_sessions",
            &mut taken,
        );
        taken
    }

    fn check(&self) -> Result<(), String> {
        if *self == Self::default() {
            return Err("set at least one fault".into());
        }
        if let Some(Delay { min_ms, max_ms }) = self.delay
            && (min_ms > max_ms || max_ms > MAX_DELAY_MS)
        {
            return Err(format!(
                "delay: min_ms must not be above max_ms, nor max_ms above {MAX_DELAY_MS}"
            ));
        }
        if let Some(slow) = self.slow_output
            && (slow.chunk_bytes == 0 || slow.interval_ms > MAX_INTERVAL_MS)
        {
            return Err(format!(
                "slow_output: chunk_bytes must be at least 1, and interval_ms at most \
                 {MAX_INTERVAL_MS}"
            ));
        }
        for (name, rate) in [
            ("auth_failure_rate", self.auth_failure_rate),
            ("refuse_rate", self.refuse_rate),
            ("hang_rate", self.hang_rate),
            ("drop_rate", self.drop_rate),
        ] {
            if rate.is_some_and(|rate| !(0.0..=1.0).contains(&rate)) {
                return Err(format!("{name} must be between 0 and 1"));
            }
        }
        Ok(())
    }

    /// Whether anything can go wrong. Settings can also turn a fault off.
    pub fn is_active(&self) -> bool {
        let rates = [
            self.auth_failure_rate,
            self.refuse_rate,
            self.hang_rate,
            self.drop_rate,
        ];
        self.delay.is_some_and(|delay| delay.max_ms > 0)
            || self.chunks().is_some()
            || rates.into_iter().flatten().any(|rate| rate > 0.0)
            || self.session_limit().is_some()
    }

    /// Whether every connection is refused.
    pub fn refuses_all(&self) -> bool {
        self.refuse_rate.is_some_and(|rate| rate >= 1.0)
    }

    pub fn session_limit(&self) -> Option<u32> {
        self.max_sessions.filter(|limit| *limit > 0)
    }

    pub fn chunks(&self) -> Option<SlowOutput> {
        self.slow_output.filter(|slow| slow.interval_ms > 0)
    }
}

fn enabled_by_default() -> bool {
    true
}

/// Faults for the whole fleet, for tags or for single devices.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FaultPolicy {
    pub name: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    /// Apply to every device.
    #[serde(default)]
    pub fleet: bool,
    /// Apply to devices with any of these tags.
    #[serde(default)]
    pub tags: BTreeSet<String>,
    /// Apply to the devices with these IDs.
    #[serde(default)]
    pub devices: BTreeSet<u32>,
    pub faults: Faults,
}

/// How a policy reaches a device, nearest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    Device,
    Tag,
    Fleet,
}

impl FaultPolicy {
    pub fn check(&self) -> Result<(), String> {
        let printable = !self.name.contains(|c: char| c.is_control() || c == '/');
        if self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.len() > 64
            || !printable
        {
            return Err(format!(
                "policy name {:?} must be 1 to 64 characters without `/` or spaces at the ends",
                self.name
            ));
        }
        let named = |e| format!("fault policy {:?}: {e}", self.name);
        self.faults.check().map_err(named)
    }

    pub fn applies_to(&self, id: u32, tags: &BTreeSet<String>) -> bool {
        self.reach(id, tags).is_some()
    }

    fn reach(&self, id: u32, tags: &BTreeSet<String>) -> Option<Reach> {
        if !self.enabled {
            None
        } else if self.devices.contains(&id) {
            Some(Reach::Device)
        } else if self.tags.iter().any(|tag| tags.contains(tag)) {
            Some(Reach::Tag)
        } else {
            self.fleet.then_some(Reach::Fleet)
        }
    }
}

/// What applies to one device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, ToSchema)]
pub struct EffectiveFaults {
    pub faults: Faults,
    /// The policy that each setting comes from, such as
    /// `{"delay": "slow-lab"}`.
    pub from: BTreeMap<String, String>,
}

/// Combines policies setting by setting. The nearest policy that decides a
/// setting wins: one for the device, then one for a tag, then one for the
/// fleet. Among equals, the first by name wins.
pub fn effective_faults<'a>(
    policies: impl IntoIterator<Item = &'a FaultPolicy>,
    id: u32,
    tags: &BTreeSet<String>,
) -> EffectiveFaults {
    let mut found: Vec<(Reach, &FaultPolicy)> = policies
        .into_iter()
        .filter_map(|policy| Some((policy.reach(id, tags)?, policy)))
        .collect();
    found.sort_by_key(|(reach, policy)| (*reach, policy.name.as_str()));
    let mut effective = EffectiveFaults::default();
    for (_, policy) in found {
        for setting in effective.faults.fill_from(&policy.faults) {
            let from = policy.name.clone();
            effective.from.insert(setting.to_owned(), from);
        }
    }
    effective
}

/// What happens to a connection before it is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Serve,
    Refuse,
    Hang,
}

/// The random choices for one connection. They depend only on the seed, the
/// device, the number of the connection on that device and the number of the
/// command on that connection. What happens on other devices or connections at
/// the same time makes no difference.
#[derive(Debug, Clone, Copy)]
pub struct Dice {
    seed: u64,
    device: u32,
    connection: u64,
}

impl Dice {
    pub fn new(seed: u64, device: u32, connection: u64) -> Self {
        Self {
            seed,
            device,
            connection,
        }
    }

    pub fn admission(&self, faults: &Faults) -> Admission {
        if self.hits(faults.refuse_rate, "refuse", 0) {
            Admission::Refuse
        } else if self.hits(faults.hang_rate, "hang", 0) {
            Admission::Hang
        } else {
            Admission::Serve
        }
    }

    pub fn rejects_logins(&self, faults: &Faults) -> bool {
        self.hits(faults.auth_failure_rate, "auth", 0)
    }

    pub fn delay(&self, faults: &Faults, command: u64) -> Duration {
        let Some(Delay { min_ms, max_ms }) = faults.delay else {
            return Duration::ZERO;
        };
        let span = f64::from(max_ms.saturating_sub(min_ms));
        let milliseconds = f64::from(min_ms) + span * self.roll("delay", command);
        Duration::from_secs_f64(milliseconds / 1000.0)
    }

    /// How much of an output of this many bytes to send before the connection
    /// is dropped, if it is: at least one byte, but never everything.
    pub fn cut(&self, faults: &Faults, command: u64, length: usize) -> Option<usize> {
        if length < 2 || !self.hits(faults.drop_rate, "drop", command) {
            return None;
        }
        let cut = (length as f64 * self.roll("cut", command)) as usize;
        Some(cut.clamp(1, length - 1))
    }

    fn hits(&self, rate: Option<f64>, what: &str, command: u64) -> bool {
        rate.is_some_and(|rate| self.roll(what, command) < rate)
    }

    /// A number from 0 up to but not including 1.
    fn roll(&self, what: &str, command: u64) -> f64 {
        let mut hash = Sha256::new();
        hash.update(b"mocknet fault v1\0");
        hash.update(self.seed.to_be_bytes());
        hash.update(self.device.to_be_bytes());
        hash.update(self.connection.to_be_bytes());
        hash.update(command.to_be_bytes());
        hash.update(what.as_bytes());
        let digest = hash.finalize();
        let number = digest
            .iter()
            .take(4)
            .fold(0u32, |n, byte| (n << 8) | u32::from(*byte));
        f64::from(number) / (f64::from(u32::MAX) + 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(name: &str, faults: Faults) -> FaultPolicy {
        FaultPolicy {
            name: name.into(),
            enabled: true,
            fleet: false,
            tags: BTreeSet::new(),
            devices: BTreeSet::new(),
            faults,
        }
    }

    fn rate(hang_rate: f64) -> Faults {
        Faults {
            hang_rate: Some(hang_rate),
            ..Faults::default()
        }
    }

    #[test]
    fn the_nearest_policy_decides_each_setting() {
        let mut fleet = policy("a-fleet", rate(0.1));
        fleet.fleet = true;
        fleet.faults.max_sessions = Some(5);
        let mut tag = policy("b-tag", rate(0.2));
        tag.tags = ["lab".to_owned()].into();
        let mut same_tag = policy("c-tag", rate(0.3));
        same_tag.tags = tag.tags.clone();
        same_tag.faults.drop_rate = Some(0.5);
        let mut device = policy("d-device", rate(0.0));
        device.devices = [7].into();
        let mut policies = vec![device, same_tag, tag, fleet];

        let of = |policies: &[FaultPolicy], id, tags: &[&str]| {
            let tags = tags.iter().map(|tag| (*tag).to_owned()).collect();
            effective_faults(policies, id, &tags)
        };
        assert_eq!(of(&policies, 1, &[]).faults.hang_rate, Some(0.1));
        let lab = of(&policies, 1, &["lab", "x"]);
        assert_eq!(lab.faults.hang_rate, Some(0.2), "first by name");
        assert_eq!(lab.faults.drop_rate, Some(0.5), "only one decides it");
        assert_eq!(lab.faults.max_sessions, Some(5));
        assert_eq!(lab.from["hang_rate"], "b-tag");
        assert_eq!(lab.from["drop_rate"], "c-tag");
        assert_eq!(lab.from["max_sessions"], "a-fleet");
        let own = of(&policies, 7, &["lab"]);
        assert_eq!(own.faults.hang_rate, Some(0.0), "0 exempts a device");
        policies[0].enabled = false;
        assert_eq!(of(&policies, 7, &["lab"]).faults.hang_rate, Some(0.2));
    }

    #[test]
    fn mistakes_are_explained() {
        let check = |faults| policy("p", faults).check();
        assert!(check(rate(1.0)).is_ok());
        assert!(check(Faults::default()).unwrap_err().contains("at least"));
        assert!(check(rate(1.1)).unwrap_err().contains("hang_rate"));
        assert!(check(rate(f64::NAN)).is_err());
        let delay = |min_ms, max_ms| Faults {
            delay: Some(Delay { min_ms, max_ms }),
            ..Faults::default()
        };
        assert!(check(delay(5, 5)).is_ok());
        assert!(check(delay(6, 5)).is_err());
        assert!(check(delay(0, u32::MAX)).is_err());
        let slow = |chunk_bytes, interval_ms| Faults {
            slow_output: Some(SlowOutput {
                chunk_bytes,
                interval_ms,
            }),
            ..Faults::default()
        };
        assert!(check(slow(0, 5)).is_err());
        assert!(check(slow(1, 0)).is_ok(), "off");
        for name in ["", " a", "a/b", "a\n"] {
            assert!(policy(name, rate(0.5)).check().is_err(), "{name:?}");
        }
    }

    #[test]
    fn choices_repeat_and_match_their_rate() {
        let faults = Faults {
            auth_failure_rate: Some(0.25),
            drop_rate: Some(0.5),
            delay: Some(Delay {
                min_ms: 100,
                max_ms: 200,
            }),
            ..rate(0.25)
        };
        let hung = |seed| -> Vec<bool> {
            (0..4000)
                .map(|n| Dice::new(seed, 1, n).admission(&faults) == Admission::Hang)
                .collect()
        };
        assert_eq!(hung(1), hung(1));
        assert_ne!(hung(1), hung(2));
        let count = hung(1).iter().filter(|hung| **hung).count();
        assert!((900..1100).contains(&count), "{count}");

        let dice = Dice::new(1, 1, 1);
        for command in 0..1000 {
            let delay = dice.delay(&faults, command).as_secs_f64();
            assert!((0.1..=0.2).contains(&delay), "{delay}");
            if let Some(cut) = dice.cut(&faults, command, 10) {
                assert!((1..10).contains(&cut), "{cut}");
            }
        }
        assert_ne!(dice.delay(&faults, 1), dice.delay(&faults, 2));
    }

    #[test]
    fn choices_are_stable_across_releases() {
        // Changing them would make a recorded test run differently.
        let rejected: Vec<u64> = (0..20)
            .filter(|n| Dice::new(1, 1, *n).rejects_logins(&half()))
            .collect();
        assert_eq!(rejected, [0, 2, 4, 8, 13, 16, 19]);
    }

    fn half() -> Faults {
        Faults {
            auth_failure_rate: Some(0.5),
            ..Faults::default()
        }
    }

    #[test]
    fn rates_of_zero_and_one_are_certain() {
        for n in 0..1000 {
            let dice = Dice::new(9, 9, n);
            assert_eq!(dice.admission(&rate(0.0)), Admission::Serve);
            assert_eq!(dice.admission(&rate(1.0)), Admission::Hang);
        }
        let always = Faults {
            drop_rate: Some(1.0),
            ..Faults::default()
        };
        assert_eq!(Dice::new(1, 1, 1).cut(&always, 1, 1), None);
        assert_eq!(Dice::new(1, 1, 1).cut(&always, 1, 2), Some(1));
    }
}
