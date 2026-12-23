//! Generated per-device values, such as serial numbers.

use sha2::{Digest, Sha256};

const DIGITS: &[u8] = b"0123456789";
const HEX_DIGITS: &[u8] = b"0123456789abcdef";
const DIGITS_AND_LETTERS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// Keeps `multiplier * device_id` inside a `u128`, since device IDs are 32 bits.
const MAX_CAPACITY: u128 = 1 << 96;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PatternError {
    #[error(
        "pattern {0:?} has no '#', '@' or '%' placeholder, so every device would get the same value"
    )]
    NoPlaceholders(String),
    #[error("pattern {0:?} has too many placeholders")]
    TooLong(String),
    #[error("pattern {pattern:?} has only {capacity} distinct values, too few for device ID {id}")]
    Exhausted {
        pattern: String,
        capacity: u128,
        id: u32,
    },
}

/// A value template: `#` is a digit, `@` is an uppercase letter or digit, `%` is
/// a lowercase hexadecimal digit, and everything else is literal.
///
/// Device IDs are mapped to values one-to-one, so two devices can never share a
/// value, which random or hashed values could not promise.
#[derive(Debug, Clone)]
pub struct Pattern {
    text: String,
    capacity: u128,
}

impl Pattern {
    pub fn parse(text: &str) -> Result<Self, PatternError> {
        let mut capacity: u128 = 1;
        for alphabet in text.chars().filter_map(alphabet) {
            capacity *= alphabet.len() as u128;
            if capacity > MAX_CAPACITY {
                return Err(PatternError::TooLong(text.to_owned()));
            }
        }
        if capacity == 1 {
            return Err(PatternError::NoPlaceholders(text.to_owned()));
        }
        Ok(Self {
            text: text.to_owned(),
            capacity,
        })
    }

    /// Whether some value could come from both patterns.
    pub fn overlaps(&self, other: &Self) -> bool {
        let shared = |(a, b): (char, char)| match (alphabet(a), alphabet(b)) {
            (Some(a), Some(b)) => a.iter().any(|c| b.contains(c)),
            (Some(set), None) => set.iter().any(|c| char::from(*c) == b),
            (None, Some(set)) => set.iter().any(|c| char::from(*c) == a),
            (None, None) => a == b,
        };
        self.text.chars().count() == other.text.chars().count()
            && self.text.chars().zip(other.text.chars()).all(shared)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the value for a device. The variable name is part of the key so
    /// that two variables with the same pattern differ on one device.
    pub fn generate(&self, seed: u64, variable: &str, id: u32) -> Result<String, PatternError> {
        if u128::from(id) >= self.capacity {
            return Err(PatternError::Exhausted {
                pattern: self.text.clone(),
                capacity: self.capacity,
                id,
            });
        }

        // `n -> multiplier * n + offset (mod capacity)` is a one-to-one mapping
        // whenever the multiplier and the capacity share no factor.
        let (mut multiplier, offset) = self.key(seed, variable);
        while gcd(multiplier, self.capacity) != 1 {
            multiplier = (multiplier + 1) % self.capacity;
        }
        let mut number = (multiplier * u128::from(id) + offset) % self.capacity;

        let mut value: Vec<char> = self.text.chars().collect();
        for slot in value.iter_mut().rev() {
            if let Some(alphabet) = alphabet(*slot) {
                let base = alphabet.len() as u128;
                *slot = char::from(alphabet[(number % base) as usize]);
                number /= base;
            }
        }
        Ok(value.into_iter().collect())
    }

    fn key(&self, seed: u64, variable: &str) -> (u128, u128) {
        let mut hash = Sha256::new();
        hash.update(b"mocknet value v1\0");
        hash.update(seed.to_be_bytes());
        hash.update(variable.as_bytes());
        hash.update(b"\0");
        hash.update(self.text.as_bytes());
        let digest = hash.finalize();
        let (high, low) = digest.split_at(16);
        let number = |bytes: &[u8]| {
            bytes
                .iter()
                .fold(0u128, |n, byte| (n << 8) | u128::from(*byte))
                % self.capacity
        };
        (number(high), number(low))
    }
}

fn alphabet(placeholder: char) -> Option<&'static [u8]> {
    match placeholder {
        '#' => Some(DIGITS),
        '@' => Some(DIGITS_AND_LETTERS),
        '%' => Some(HEX_DIGITS),
        _ => None,
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn values_follow_the_pattern() {
        let value = Pattern::parse("FOC####@@@@")
            .unwrap()
            .generate(1, "serial", 7)
            .unwrap();
        assert_eq!(value.len(), 11);
        assert!(value.starts_with("FOC"));
        assert!(value[3..7].bytes().all(|b| b.is_ascii_digit()));
        assert!(
            value[7..]
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
        );
    }

    #[test]
    fn values_are_stable_across_releases() {
        // Changing the mapping changes every simulated serial number, so an
        // inventory system would see a whole new fleet.
        let pattern = Pattern::parse("FOC####@@@@").unwrap();
        assert_eq!(pattern.generate(1, "serial", 1).unwrap(), "FOC1489J3Y9");
    }

    #[test]
    fn values_are_unique_even_when_every_value_is_used() {
        for text in ["####", "@@", "#@#", "0%:%%"] {
            let pattern = Pattern::parse(text).unwrap();
            let capacity = u32::try_from(pattern.capacity).unwrap();
            let values: HashSet<_> = (0..capacity)
                .map(|id| pattern.generate(42, "serial", id).unwrap())
                .collect();
            assert_eq!(values.len(), capacity as usize, "{text}");
        }
    }

    #[test]
    fn seed_and_variable_change_the_value() {
        let pattern = Pattern::parse("@@@@@@@@").unwrap();
        let value = pattern.generate(1, "serial", 1).unwrap();
        assert_ne!(value, pattern.generate(2, "serial", 1).unwrap());
        assert_ne!(value, pattern.generate(1, "asset", 1).unwrap());
    }

    #[test]
    fn overlapping_patterns_are_recognized() {
        let overlap = |a, b| {
            Pattern::parse(a)
                .unwrap()
                .overlaps(&Pattern::parse(b).unwrap())
        };
        assert!(overlap("FOC####", "FOC####"));
        assert!(overlap("FOC####", "FOC1@@@"));
        assert!(overlap("A#", "@#"));
        assert!(!overlap("FOC####", "FDO####"));
        assert!(!overlap("FOC####", "FOC###"));
        assert!(!overlap("%x", "@y"));
    }

    #[test]
    fn unusable_patterns_are_rejected() {
        assert!(matches!(
            Pattern::parse("FIXED"),
            Err(PatternError::NoPlaceholders(_))
        ));
        assert!(matches!(
            Pattern::parse(&"@".repeat(40)),
            Err(PatternError::TooLong(_))
        ));
        assert!(matches!(
            Pattern::parse("#").unwrap().generate(1, "serial", 10),
            Err(PatternError::Exhausted { .. })
        ));
    }

    #[test]
    fn longest_allowed_pattern_does_not_overflow() {
        let pattern = Pattern::parse(&"@".repeat(18)).unwrap();
        assert!(pattern.generate(u64::MAX, "serial", u32::MAX).is_ok());
    }
}
