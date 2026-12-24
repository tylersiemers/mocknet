//! Hostnames for devices that are created in bulk.

use std::collections::BTreeMap;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HostnameError {
    #[error("hostname pattern {0:?} needs `{{n}}` or, for zero padding, `{{n:05}}`")]
    NoNumber(String),
    #[error(
        "hostname pattern {pattern:?}: `{{{placeholder}}}` is not `{{n}}`, `{{n:05}}` or a placeholder with a list of values"
    )]
    Placeholder {
        pattern: String,
        placeholder: String,
    },
}

/// A pattern such as `sw-{site}-{n:05}`, where `{n}` is the device ID and
/// `{site}` goes through a list of values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostnamePattern(Vec<Part>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Literal(String),
    /// The device ID, padded to this width.
    Number(usize),
    Values(Vec<String>),
}

impl HostnamePattern {
    /// Zero padding beyond the longest device ID is certainly a mistake.
    const MAX_WIDTH: usize = 10;

    pub fn parse(
        pattern: &str,
        placeholders: &BTreeMap<String, Vec<String>>,
    ) -> Result<Self, HostnameError> {
        let mut parts = Vec::new();
        let mut rest = pattern;
        while let Some((literal, tail)) = rest.split_once('{') {
            let error = |placeholder: &str| HostnameError::Placeholder {
                pattern: pattern.to_owned(),
                placeholder: placeholder.to_owned(),
            };
            let (placeholder, tail) = tail.split_once('}').ok_or_else(|| error(tail))?;
            let values = placeholders.get(placeholder).filter(|v| !v.is_empty());
            let part = match (width(placeholder), values) {
                (Some(width), _) => Part::Number(width),
                (None, Some(values)) => Part::Values(values.clone()),
                (None, None) => return Err(error(placeholder)),
            };
            parts.extend([Part::Literal(literal.to_owned()), part]);
            rest = tail;
        }
        if !parts.iter().any(|part| matches!(part, Part::Number(_))) {
            return Err(HostnameError::NoNumber(pattern.to_owned()));
        }
        parts.push(Part::Literal(rest.to_owned()));
        Ok(Self(parts))
    }

    /// `round` chooses among the values of each placeholder in turn.
    pub fn hostname(&self, id: u32, round: usize) -> String {
        let part = |part: &Part| match part {
            Part::Literal(text) => text.clone(),
            Part::Number(width) => format!("{id:0width$}"),
            Part::Values(values) => values[round % values.len()].clone(),
        };
        self.0.iter().map(part).collect()
    }
}

fn width(placeholder: &str) -> Option<usize> {
    let format = placeholder.strip_prefix('n')?;
    if format.is_empty() {
        return Some(0);
    }
    let digits = format.strip_prefix(":0")?;
    let width = digits.parse().ok()?;
    (digits.bytes().all(|b| b.is_ascii_digit()) && width <= HostnamePattern::MAX_WIDTH)
        .then_some(width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_padded_but_never_cut() {
        let name = |pattern, id| {
            HostnamePattern::parse(pattern, &BTreeMap::new())
                .unwrap()
                .hostname(id, 0)
        };
        assert_eq!(name("sw-{n:05}", 42), "sw-00042");
        assert_eq!(name("sw-{n:02}", 12345), "sw-12345");
        assert_eq!(name("{n}.rack{n:03}.lab", 7), "7.rack007.lab");
    }

    #[test]
    fn placeholders_go_through_their_values() {
        let sites = BTreeMap::from([("site".to_owned(), vec!["ams".to_owned(), "fra".to_owned()])]);
        let pattern = HostnamePattern::parse("sw-{site}-{n:03}", &sites).unwrap();
        let names: Vec<_> = (0..3).map(|i| pattern.hostname(i, i as usize)).collect();
        assert_eq!(names, ["sw-ams-000", "sw-fra-001", "sw-ams-002"]);
        assert!(HostnamePattern::parse("sw-{site}", &sites).is_err());
    }

    #[test]
    fn mistakes_are_rejected() {
        assert!(matches!(
            HostnamePattern::parse("switch", &BTreeMap::new()),
            Err(HostnameError::NoNumber(_))
        ));
        for bad in [
            "sw-{site}-{n}",
            "sw-{n",
            "sw-{n:5}",
            "sw-{n:0}x{",
            "sw-{n:0999}",
        ] {
            assert!(
                matches!(
                    HostnamePattern::parse(bad, &BTreeMap::new()),
                    Err(HostnameError::Placeholder { .. })
                ),
                "{bad}"
            );
        }
    }
}
