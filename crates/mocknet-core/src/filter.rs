//! Output pipes, such as `show version | include uptime`.

use std::collections::BTreeMap;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Limits the memory one client-supplied pattern can use.
const MAX_REGEX_SIZE: usize = 1 << 20;

/// What a pipe keyword does. Profiles choose the keywords.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Filter {
    /// Keep matching lines.
    Include,
    /// Drop matching lines.
    Exclude,
    /// Start at the first matching line.
    Begin,
    /// Keep matching lines and the more-indented lines below each.
    Section,
    /// Show everything without paging. Takes no pattern.
    NoMore,
}

#[derive(Debug)]
pub enum Stage {
    Lines(Filter, Regex),
    NoMore,
}

/// Parses what follows the first `|`. Returns `None` if it is not valid.
///
/// A pattern may contain `|` itself, as in `include up|down`. It only ends at a
/// ` | ` that is followed by another keyword typed in full.
pub fn parse(text: &str, keywords: &BTreeMap<String, Filter>) -> Option<Vec<Stage>> {
    let mut stages = Vec::new();
    let mut rest = Some(text.trim());
    while let Some(text) = rest {
        let (keyword, argument) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let filter = find_keyword(keyword, keywords)?;
        let next = argument.match_indices("| ").find(|(at, _)| {
            let starts_word = argument[..*at]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace);
            let keyword = argument[at + 2..].split_whitespace().next();
            starts_word && keyword.is_some_and(|word| keywords.contains_key(word))
        });
        let (pattern, following) = match next {
            Some((at, _)) => (&argument[..at], Some(argument[at + 2..].trim())),
            None => (argument, None),
        };
        rest = following;
        let pattern = unquote(pattern.trim());
        stages.push(match (filter, pattern.is_empty()) {
            (Filter::NoMore, true) => Stage::NoMore,
            (Filter::NoMore, false) | (_, true) => return None,
            (filter, false) => Stage::Lines(filter, compile(pattern)?),
        });
    }
    Some(stages)
}

fn find_keyword(typed: &str, keywords: &BTreeMap<String, Filter>) -> Option<Filter> {
    if typed.is_empty() {
        return None;
    }
    if let Some(filter) = keywords.get(typed) {
        return Some(*filter);
    }
    let mut candidates = keywords.iter().filter(|(word, _)| word.starts_with(typed));
    let (_, filter) = candidates.next()?;
    candidates.next().is_none().then_some(*filter)
}

fn unquote(pattern: &str) -> &str {
    pattern
        .strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .unwrap_or(pattern)
}

/// Text that is not a valid regex, such as `(`, is searched for literally.
fn compile(pattern: &str) -> Option<Regex> {
    let build = |pattern: &str| {
        RegexBuilder::new(pattern)
            .size_limit(MAX_REGEX_SIZE)
            .dfa_size_limit(MAX_REGEX_SIZE)
            .build()
    };
    build(pattern)
        .or_else(|_| build(&regex::escape(pattern)))
        .ok()
}

impl Stage {
    pub fn apply(&self, text: &str) -> String {
        let Self::Lines(filter, regex) = self else {
            return text.to_owned();
        };
        let mut output = String::new();
        let mut begun = false;
        let mut section: Option<usize> = None;
        for line in text.lines() {
            let matches = regex.is_match(line);
            let keep = match filter {
                Filter::Include => matches,
                Filter::Exclude => !matches,
                Filter::Begin => {
                    begun |= matches;
                    begun
                }
                Filter::Section => {
                    let indent = line.len() - line.trim_start().len();
                    let inside = section.is_some_and(|start| indent > start);
                    if !inside {
                        section = matches.then_some(indent);
                    }
                    inside || matches
                }
                Filter::NoMore => true,
            };
            if keep {
                output.push_str(line);
                output.push('\n');
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
interface Gi1
 description up
 no shutdown
interface Gi2
 shutdown
router ospf 1
 network a
";

    fn run(pipe: &str) -> Option<String> {
        let keywords = [
            ("include", Filter::Include),
            ("exclude", Filter::Exclude),
            ("begin", Filter::Begin),
            ("section", Filter::Section),
            ("no-more", Filter::NoMore),
        ]
        .map(|(word, filter)| (word.to_owned(), filter))
        .into();
        let stages = parse(pipe, &keywords)?;
        Some(
            stages
                .iter()
                .fold(TEXT.to_owned(), |text, stage| stage.apply(&text)),
        )
    }

    #[test]
    fn each_filter_selects_its_lines() {
        assert_eq!(
            run("include ^interface").unwrap(),
            "interface Gi1\ninterface Gi2\n"
        );
        assert_eq!(
            run("exclude shut|desc|net").unwrap(),
            "interface Gi1\ninterface Gi2\nrouter ospf 1\n"
        );
        assert_eq!(run("begin ospf").unwrap(), "router ospf 1\n network a\n");
        assert_eq!(
            run("section Gi1|ospf").unwrap(),
            "interface Gi1\n description up\n no shutdown\nrouter ospf 1\n network a\n"
        );
        assert_eq!(run("no-more").unwrap(), TEXT);
        assert_eq!(run("include nothing").unwrap(), "");
    }

    #[test]
    fn keywords_can_be_abbreviated_and_patterns_quoted() {
        assert_eq!(run("i Gi2").unwrap(), "interface Gi2\n");
        assert_eq!(run("include \"no shut\"").unwrap(), " no shutdown\n");
    }

    #[test]
    fn pipes_can_be_chained() {
        assert_eq!(
            run("include shutdown | exclude no | no-more").unwrap(),
            " shutdown\n"
        );
        assert_eq!(
            run("include Gi1 | Gi2").unwrap(),
            "interface Gi2\n",
            "not a keyword, so the bar belongs to the regex"
        );
    }

    #[test]
    fn invalid_pipes_are_refused() {
        for pipe in ["", "count", "include", "include | begin x", "no-more x"] {
            assert_eq!(run(pipe), None, "{pipe:?}");
        }
    }

    #[test]
    fn hostile_patterns_are_harmless() {
        assert_eq!(run("include (").unwrap(), "");
        assert_eq!(run("include ((a{1000}){1000}){1000}").unwrap(), "");
        assert_eq!(run("include (x+x+)+y").unwrap(), "");
    }
}
