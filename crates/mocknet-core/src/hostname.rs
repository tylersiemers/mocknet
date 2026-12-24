//! Hostnames for devices that are created in bulk.

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HostnameError {
    #[error("hostname pattern {0:?} needs `{{n}}` or, for zero padding, `{{n:05}}`")]
    NoNumber(String),
    #[error("hostname pattern {pattern:?}: `{{{placeholder}}}` is not `{{n}}` or `{{n:05}}`")]
    Placeholder {
        pattern: String,
        placeholder: String,
    },
}

/// A pattern such as `sw-lab-{n:05}`, where `{n}` is the device ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostnamePattern {
    /// Literal text, each followed by a number padded to the given width.
    parts: Vec<(String, usize)>,
    end: String,
}

impl HostnamePattern {
    /// Zero padding beyond the longest device ID is certainly a mistake.
    const MAX_WIDTH: usize = 10;

    pub fn parse(pattern: &str) -> Result<Self, HostnameError> {
        let mut parts = Vec::new();
        let mut rest = pattern;
        while let Some((literal, tail)) = rest.split_once('{') {
            let error = |placeholder: &str| HostnameError::Placeholder {
                pattern: pattern.to_owned(),
                placeholder: placeholder.to_owned(),
            };
            let (placeholder, tail) = tail.split_once('}').ok_or_else(|| error(tail))?;
            let width = width(placeholder).ok_or_else(|| error(placeholder))?;
            parts.push((literal.to_owned(), width));
            rest = tail;
        }
        if parts.is_empty() {
            return Err(HostnameError::NoNumber(pattern.to_owned()));
        }
        Ok(Self {
            parts,
            end: rest.to_owned(),
        })
    }

    pub fn hostname(&self, id: u32) -> String {
        let mut name = String::new();
        for (literal, width) in &self.parts {
            name.push_str(literal);
            name.push_str(&format!("{id:0width$}"));
        }
        name.push_str(&self.end);
        name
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
        let name = |pattern, id| HostnamePattern::parse(pattern).unwrap().hostname(id);
        assert_eq!(name("sw-{n:05}", 42), "sw-00042");
        assert_eq!(name("sw-{n:02}", 12345), "sw-12345");
        assert_eq!(name("{n}.rack{n:03}.lab", 7), "7.rack007.lab");
    }

    #[test]
    fn mistakes_are_rejected() {
        assert!(matches!(
            HostnamePattern::parse("switch"),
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
                    HostnamePattern::parse(bad),
                    Err(HostnameError::Placeholder { .. })
                ),
                "{bad}"
            );
        }
    }
}
