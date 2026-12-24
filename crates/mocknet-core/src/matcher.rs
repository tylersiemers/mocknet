//! Matching what a client typed against known commands.

use std::collections::HashMap;

use regex::Regex;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What a profile author writes to name a command: its full text, or
/// `{ regex: ... }`, which must match the whole command.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum PatternSource {
    Text(String),
    Regex(RegexSource),
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegexSource {
    regex: String,
}

impl From<&str> for PatternSource {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl std::fmt::Display for PatternSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => write!(f, "{:?}", normalize(text)),
            Self::Regex(source) => write!(f, "regex {:?}", source.regex),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MatchError {
    #[error("a command has an empty match")]
    Empty,
    #[error("command {0} is defined twice")]
    Duplicate(String),
    #[error("{0} is not a valid regular expression: {1}")]
    Regex(String, String),
}

#[derive(Debug)]
enum Pattern {
    Words(Vec<String>),
    Regex(Regex),
}

#[derive(Debug)]
struct Entry<T> {
    pattern: Pattern,
    /// Modes the command works in; `None` means all.
    modes: Option<Vec<String>>,
    value: T,
}

impl<T> Entry<T> {
    fn works_in(&self, mode: &str) -> bool {
        self.modes
            .as_ref()
            .is_none_or(|modes| modes.iter().any(|m| m == mode))
    }
}

/// The commands of one resolution level.
#[derive(Debug)]
pub struct Matcher<T> {
    entries: Vec<Entry<T>>,
    exact: HashMap<String, Vec<usize>>,
}

/// Named groups of the regex that matched.
pub type Captures = Vec<(String, String)>;

#[derive(Debug)]
pub enum Lookup<'a, T> {
    Found(&'a T, Captures),
    /// The command abbreviates more than one known command.
    Ambiguous,
    Missing,
}

/// Which kinds of match a lookup accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accept {
    ExactOnly,
    ExactOrRegex,
    Any,
}

impl<T> Default for Matcher<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            exact: HashMap::new(),
        }
    }
}

impl<T> Matcher<T> {
    /// Adds a command, which must differ from every other one in its modes.
    pub fn add(
        &mut self,
        source: &PatternSource,
        modes: Option<Vec<String>>,
        value: T,
    ) -> Result<(), MatchError> {
        if let PatternSource::Text(text) = source {
            let earlier = self.exact.get(&normalize(text));
            let clash = earlier.into_iter().flatten().any(|index| {
                match (&self.entries[*index].modes, &modes) {
                    (Some(a), Some(b)) => a.iter().any(|mode| b.contains(mode)),
                    _ => true,
                }
            });
            if clash {
                return Err(MatchError::Duplicate(source.to_string()));
            }
        }
        self.add_fallback(source, modes, value)
    }

    /// Adds a command that gives way to an earlier one with the same text.
    pub fn add_fallback(
        &mut self,
        source: &PatternSource,
        modes: Option<Vec<String>>,
        value: T,
    ) -> Result<(), MatchError> {
        let pattern = match source {
            PatternSource::Text(text) => {
                let text = normalize(text);
                if text.is_empty() {
                    return Err(MatchError::Empty);
                }
                let words = text.split(' ').map(str::to_owned).collect();
                self.exact.entry(text).or_default().push(self.entries.len());
                Pattern::Words(words)
            }
            PatternSource::Regex(RegexSource { regex }) => {
                let invalid =
                    |e: regex::Error| MatchError::Regex(format!("{regex:?}"), e.to_string());
                // Compiled alone first: `a)(b` is only valid inside the group.
                Regex::new(regex).map_err(invalid)?;
                Pattern::Regex(Regex::new(&format!("^(?:{regex})$")).map_err(invalid)?)
            }
        };
        self.entries.push(Entry {
            pattern,
            modes,
            value,
        });
        Ok(())
    }

    /// Finds a normalized command. Exact matches beat abbreviations, which
    /// beat regexes; among regexes the first one defined wins.
    pub fn find(&self, command: &str, mode: &str, accept: Accept) -> Lookup<'_, T> {
        let exact = self.exact.get(command).into_iter().flatten();
        for entry in exact.map(|index| &self.entries[*index]) {
            if entry.works_in(mode) {
                return Lookup::Found(&entry.value, Captures::new());
            }
        }
        if accept == Accept::Any {
            match self.abbreviated(command, mode) {
                Lookup::Missing => {}
                found => return found,
            }
        }
        if accept != Accept::ExactOnly {
            for entry in &self.entries {
                if let Pattern::Regex(regex) = &entry.pattern
                    && entry.works_in(mode)
                    && let Some(captures) = regex.captures(command)
                {
                    let value = |name| captures.name(name).map_or("", |m| m.as_str());
                    let captures = regex
                        .capture_names()
                        .flatten()
                        .map(|name| (name.to_owned(), value(name).to_owned()))
                        .collect();
                    return Lookup::Found(&entry.value, captures);
                }
            }
        }
        Lookup::Missing
    }

    /// Compares word by word, as a real command parser does: a word typed in
    /// full rules out longer words that merely start with it.
    fn abbreviated(&self, command: &str, mode: &str) -> Lookup<'_, T> {
        let typed: Vec<&str> = command.split(' ').collect();
        let mut candidates: Vec<(&[String], &T)> = Vec::new();
        for entry in &self.entries {
            if let Pattern::Words(words) = &entry.pattern
                && words.len() == typed.len()
                && words.iter().zip(&typed).all(|(w, t)| abbreviates(t, w))
                && entry.works_in(mode)
            {
                candidates.push((words, &entry.value));
            }
        }
        for (i, typed) in typed.iter().enumerate() {
            if candidates.iter().any(|(words, _)| words[i] == *typed) {
                candidates.retain(|(words, _)| words[i] == *typed);
            }
        }
        match candidates.split_first() {
            None => Lookup::Missing,
            // Several entries can share one text; the first takes precedence.
            Some(((words, value), rest)) if rest.iter().all(|(w, _)| w == words) => {
                Lookup::Found(value, Captures::new())
            }
            Some(_) => Lookup::Ambiguous,
        }
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().map(|entry| &entry.value)
    }
}

/// Whether `typed` can stand for `word`. A word ending in a digit is a value
/// such as `Gi1/0/1`, which must not be taken for `Gi1/0/10`.
fn abbreviates(typed: &str, word: &str) -> bool {
    typed == word || (word.starts_with(typed) && !typed.ends_with(|c: char| c.is_ascii_digit()))
}

/// Names of the groups that a regex will capture.
pub fn capture_names(source: &PatternSource) -> Vec<String> {
    let PatternSource::Regex(source) = source else {
        return Vec::new();
    };
    Regex::new(&source.regex).map_or_else(
        |_| Vec::new(),
        |regex| {
            let names = regex.capture_names().flatten();
            names.map(str::to_owned).collect()
        },
    )
}

/// Trims a command and collapses runs of whitespace.
pub fn normalize(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regex(text: &str) -> PatternSource {
        PatternSource::Regex(RegexSource { regex: text.into() })
    }

    fn matcher(commands: &[&str]) -> Matcher<String> {
        let mut matcher = Matcher::default();
        for command in commands {
            matcher
                .add(&(*command).into(), None, (*command).to_owned())
                .unwrap();
        }
        matcher
    }

    fn find(matcher: &Matcher<String>, command: &str) -> String {
        match matcher.find(command, "main", Accept::Any) {
            Lookup::Found(value, _) => value.clone(),
            Lookup::Ambiguous => "(ambiguous)".into(),
            Lookup::Missing => "(missing)".into(),
        }
    }

    #[test]
    fn abbreviations_must_be_unambiguous() {
        let m = matcher(&["show version", "show vlan", "show inventory", "ping"]);
        assert_eq!(find(&m, "sh ver"), "show version");
        assert_eq!(find(&m, "s i"), "show inventory");
        assert_eq!(find(&m, "sh v"), "(ambiguous)");
        assert_eq!(find(&m, "show"), "(missing)", "every word is needed");
        assert_eq!(find(&m, "show versions"), "(missing)");
        assert_eq!(find(&m, "how version"), "(missing)");
    }

    #[test]
    fn a_word_typed_in_full_beats_longer_words() {
        let m = matcher(&[
            "show ip route",
            "show ipv6 route",
            "show ipv6 interface",
            "show interface status",
            "show interfaces status",
        ]);
        assert_eq!(find(&m, "sh ip ro"), "show ip route");
        assert_eq!(find(&m, "sh ipv ro"), "show ipv6 route");
        assert_eq!(find(&m, "show interface stat"), "show interface status");
        assert_eq!(find(&m, "show int stat"), "(ambiguous)");
    }

    #[test]
    fn numbers_are_never_abbreviated() {
        let m = matcher(&["show vlan 10", "show interface Gi1/0/10"]);
        assert_eq!(find(&m, "sh vl 1"), "(missing)");
        assert_eq!(find(&m, "sh int Gi1/0/1"), "(missing)");
        assert_eq!(find(&m, "sh int Gi1/0/10"), "show interface Gi1/0/10");
    }

    #[test]
    fn exact_beats_abbreviation_beats_regex() {
        let mut m = matcher(&["show versions", "show version"]);
        m.add(&regex("show .*"), None, "regex".into()).unwrap();
        m.add(&regex("show v.*"), None, "later".into()).unwrap();
        assert_eq!(find(&m, "show version"), "show version");
        assert_eq!(find(&m, "sho versions"), "show versions");
        assert_eq!(find(&m, "show vlan"), "regex", "the first regex wins");
        assert_eq!(find(&m, "xshow vlan"), "(missing)", "regexes are anchored");
    }

    #[test]
    fn regexes_capture_named_groups() {
        let mut m = Matcher::default();
        let source = regex(r"show port (?P<port>\S+)( detail(?P<extra>s))?");
        m.add(&source, None, ()).unwrap();
        let Lookup::Found((), captures) = m.find("show port 1/1", "main", Accept::Any) else {
            panic!("no match");
        };
        let expected = [("port", "1/1"), ("extra", "")];
        assert_eq!(
            captures,
            expected.map(|(k, v)| (k.to_owned(), v.to_owned()))
        );
        assert_eq!(capture_names(&source), ["port", "extra"]);
    }

    #[test]
    fn modes_limit_a_command_and_allow_the_same_text_twice() {
        let modes = |list: &[&str]| Some(list.iter().map(|m| (*m).to_owned()).collect());
        let mut m = Matcher::default();
        m.add(&"exit".into(), modes(&["a"]), 1).unwrap();
        m.add(&"exit".into(), modes(&["b"]), 2).unwrap();
        assert!(matches!(
            m.find("exit", "b", Accept::Any),
            Lookup::Found(2, _)
        ));
        assert!(matches!(
            m.find("ex", "a", Accept::Any),
            Lookup::Found(1, _)
        ));
        assert!(matches!(m.find("exit", "c", Accept::Any), Lookup::Missing));
        assert!(m.add(&"exit".into(), modes(&["c", "b"]), 3).is_err());
        assert!(m.add(&" exit ".into(), None, 3).is_err());
    }

    #[test]
    fn bad_patterns_are_rejected() {
        let mut m = Matcher::default();
        assert!(matches!(
            m.add(&"  ".into(), None, ()),
            Err(MatchError::Empty)
        ));
        for bad in ["(", "a)(b"] {
            assert!(matches!(
                m.add(&regex(bad), None, ()),
                Err(MatchError::Regex(..))
            ));
        }
    }
}
