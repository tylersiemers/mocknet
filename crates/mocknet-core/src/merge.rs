//! Combining a new version of a profile with what a user changed in the old one.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value};

use crate::profile::{ProfileError, ProfileSource};

/// The new version of a profile with the user's changes on top.
#[derive(Debug)]
pub struct Merged {
    pub yaml: String,
    /// What both sides changed, so that the user's version was kept.
    pub kept: Vec<String>,
}

/// Applies the changes from `base` to `mine` to the version `new`. Settings,
/// modes, variables, commands and so on count one by one. Where both sides
/// changed the same one, `mine` wins.
pub fn merge_profiles(base: &str, mine: &str, new: &str) -> Result<Merged, ProfileError> {
    let parts = |yaml: &str| Parts::new(&ProfileSource::from_yaml(yaml)?);
    let (merged, kept) = Parts::merge(&parts(base)?, &parts(mine)?, &parts(new)?);
    // Merging the text keeps comments. It only counts if it means the same.
    let text = diffy::merge(base, mine, new).ok();
    let candidates = text.into_iter().chain([new.to_owned()]);
    for yaml in candidates {
        if parts(&yaml).is_ok_and(|parts| parts == merged) {
            return Ok(Merged { yaml, kept });
        }
    }
    let yaml = merged.into_source()?.to_yaml()?;
    Ok(Merged { yaml, kept })
}

/// How much two versions of a profile have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Similarity {
    /// Settings, commands and so on that are the same in both.
    pub same: usize,
    /// Those that differ or that only one of them has.
    pub different: usize,
}

pub fn compare_profiles(
    one: &ProfileSource,
    other: &ProfileSource,
) -> Result<Similarity, ProfileError> {
    let (one, other) = (Parts::new(one)?, Parts::new(other)?);
    let same = one.0.iter().filter(|(k, v)| other.get(k) == Some(v));
    let same = same.count();
    Ok(Similarity {
        same,
        different: one.0.len() + other.0.len() - 2 * same,
    })
}

/// Names one part of a profile.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    field: String,
    /// The mode, variable, command or the like. `None` for the field itself.
    item: Option<String>,
    /// Counts items of the same name, which lists can have.
    repeat: usize,
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.item {
            Some(item) => write!(f, "{} {item}", self.field),
            None => write!(f, "{}", self.field),
        }
    }
}

/// A profile taken apart, in order.
#[derive(Debug, PartialEq)]
struct Parts(Vec<(Key, Value)>);

impl Parts {
    fn new(source: &ProfileSource) -> Result<Self, ProfileError> {
        let mut parts = Vec::new();
        let Value::Object(fields) = serde_json::to_value(source).map_err(unreadable)? else {
            return Ok(Self(parts));
        };
        for (field, value) in fields {
            let key = |item, repeat| Key {
                field: field.clone(),
                item,
                repeat,
            };
            match (field.as_str(), value) {
                ("modes" | "variables", Value::Object(items)) => {
                    parts.extend(items.into_iter().map(|(k, v)| (key(Some(k), 0), v)));
                }
                ("pipes", Value::Object(items)) => {
                    // No pipes at all differs from inheriting the parent's.
                    parts.push((key(None, 0), Value::Object(Map::new())));
                    parts.extend(items.into_iter().map(|(k, v)| (key(Some(k), 0), v)));
                }
                ("commands" | "transitions", Value::Array(items)) => {
                    let mut repeats: HashMap<String, usize> = HashMap::new();
                    for item in items {
                        let name = list_item(&item);
                        let repeat = repeats.entry(name.clone()).or_default();
                        parts.push((key(Some(name), *repeat), item));
                        *repeat += 1;
                    }
                }
                (_, value) => parts.push((key(None, 0), value)),
            }
        }
        Ok(Self(parts))
    }

    fn into_source(self) -> Result<ProfileSource, ProfileError> {
        let mut fields: BTreeMap<String, Value> = BTreeMap::new();
        for (Key { field, item, .. }, value) in self.0 {
            let Some(item) = item else {
                fields.insert(field, value);
                continue;
            };
            if matches!(field.as_str(), "commands" | "transitions") {
                let list = fields.entry(field).or_insert(Value::Array(Vec::new()));
                if let Value::Array(list) = list {
                    list.push(value);
                }
            } else {
                let map = fields.entry(field).or_insert(Value::Object(Map::new()));
                if let Value::Object(map) = map {
                    map.insert(item, value);
                }
            }
        }
        let fields = Value::Object(fields.into_iter().collect());
        serde_json::from_value(fields).map_err(unreadable)
    }

    fn get(&self, key: &Key) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Also returns what both sides changed.
    fn merge(base: &Self, mine: &Self, new: &Self) -> (Self, Vec<String>) {
        let mut kept = Vec::new();
        let mut merged = Vec::new();
        for (key, value) in &mine.0 {
            let (old, new) = (base.get(key), new.get(key));
            if old == Some(value) {
                // Untouched, so it follows the new version, even out of it.
                merged.extend(new.map(|new| (key.clone(), new.clone())));
                continue;
            }
            if old != new && new != Some(value) {
                kept.push(key.to_string());
            }
            merged.push((key.clone(), value.clone()));
        }
        // What the new version adds goes after what it follows there, because
        // the first of several matching regular expressions wins.
        let mut place = 0;
        for (key, value) in &new.0 {
            if let Some(index) = merged.iter().position(|(k, _)| k == key) {
                place = index + 1;
            } else if base.get(key).is_none() {
                merged.insert(place, (key.clone(), value.clone()));
                place += 1;
            } else if base.get(key) != Some(value) {
                kept.push(format!("{key} (deleted)"));
            }
        }
        (Self(merged), kept)
    }
}

/// What a command or a transition is known by.
fn list_item(item: &Value) -> String {
    let pattern = |value: &Value| match (value, value.get("regex")) {
        (Value::String(text), _) => format!("{:?}", crate::normalize(text)),
        (_, Some(Value::String(regex))) => format!("regex {regex:?}"),
        _ => value.to_string(),
    };
    match item.get("match") {
        Some(command) => pattern(command),
        None => format!("{} from {}", pattern(&item["command"]), item["from"]),
    }
}

fn unreadable(error: serde_json::Error) -> ProfileError {
    ProfileError::Yaml(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r#"# From the release.
name: acme
vendor: Acme
os: AcmeOS
initial_mode: main
modes:
  main: { prompt: "> " }
unknown_command: "what?"
variables:
  version: "1"
  model: A
commands:
  - match: show version
    output: version {{ version }}

  - match: show model   # a comment
    output: "{{ model }}"

  - match: { regex: "show .*" }
    output: nothing
"#;

    fn merge(edit: impl Fn(&str) -> String, release: impl Fn(&str) -> String) -> Merged {
        let (mine, new) = (edit(BASE), release(BASE));
        assert!(mine != BASE && new != BASE, "a replacement had no effect");
        let merged = merge_profiles(BASE, &mine, &new).unwrap();
        crate::Profile::from_yaml(&merged.yaml).unwrap();
        merged
    }

    fn commands(yaml: &str) -> Vec<(String, String)> {
        let source = ProfileSource::from_yaml(yaml).unwrap();
        let commands = source.commands().iter();
        commands
            .map(|c| (c.r#match.to_string(), c.output.clone()))
            .collect()
    }

    #[test]
    fn changes_in_different_places_are_combined_with_their_comments() {
        let merged = merge(
            |yaml| yaml.replace("model: A", "model: B   # mine"),
            |yaml| yaml.replace("output: version", "output: release") + "# new\n",
        );
        assert!(merged.kept.is_empty());
        for part in [
            "# From the release.",
            "model: B   # mine",
            "release {{",
            "# new",
        ] {
            assert!(merged.yaml.contains(part), "{part}: {}", merged.yaml);
        }
    }

    #[test]
    fn both_sides_can_add_and_remove_commands_in_the_same_place() {
        let mine = "  - { match: show mine, output: mine }\n";
        let new = "  - { match: show new, output: new }\n";
        let model = "  - match: show model   # a comment\n    output: \"{{ model }}\"\n";
        let merged = merge(
            |yaml| yaml.to_owned() + mine,
            |yaml| yaml.replace(model, "") + new,
        );
        assert!(merged.kept.is_empty());
        let names: Vec<String> = commands(&merged.yaml).into_iter().map(|c| c.0).collect();
        let expected = [
            "\"show version\"",
            "regex \"show .*\"",
            "\"show new\"",
            "\"show mine\"",
        ];
        assert_eq!(names, expected);
    }

    #[test]
    fn a_new_command_stays_ahead_of_the_regex_that_it_was_put_before() {
        let new = "  - match: { regex: \"show .*\" }";
        let special = "  - { match: { regex: \"show x.*\" }, output: x }\n";
        let merged = merge(
            |yaml| yaml.to_owned() + "  - { match: mine, output: mine }\n",
            |yaml| yaml.replace(new, &format!("{special}{new}")),
        );
        let names: Vec<String> = commands(&merged.yaml).into_iter().map(|c| c.0).collect();
        assert_eq!(names[2], "regex \"show x.*\"");
        assert_eq!(names[3], "regex \"show .*\"");
    }

    #[test]
    fn the_users_version_wins_where_both_changed_the_same() {
        let model = "  - match: show model   # a comment\n    output: \"{{ model }}\"\n";
        let merged = merge(
            |yaml| {
                yaml.replace("output: version", "output: mine")
                    .replace(model, "")
            },
            |yaml| {
                let yaml = yaml.replace("output: version", "output: release");
                yaml.replace("\"{{ model }}\"", "\"model {{ model }}\"")
            },
        );
        assert_eq!(
            merged.kept,
            [
                "commands \"show version\"",
                "commands \"show model\" (deleted)"
            ]
        );
        let commands = commands(&merged.yaml);
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].1, "mine {{ version }}");
    }

    #[test]
    fn settings_modes_variables_and_pipes_count_one_by_one() {
        let merged = merge(
            |yaml| {
                yaml.replace("os: AcmeOS", "os: Mine\npipes: {}")
                    .replace("  model: A", "  model: A\n  mine: x")
            },
            |yaml| {
                yaml.replace("vendor: Acme", "vendor: Acme Inc.\nssh_version: New")
                    .replace("  model: A", "  model: A2\n  new: z1")
                    .replace("modes:", "modes:\n  config: { prompt: \"# \" }")
            },
        );
        let source = ProfileSource::from_yaml(&merged.yaml).unwrap();
        let source = serde_json::to_value(source).unwrap();
        assert_eq!(
            (&source["os"], &source["vendor"]),
            (&"Mine".into(), &"Acme Inc.".into())
        );
        assert_eq!(source["ssh_version"], "New");
        assert_eq!(source["pipes"], serde_json::json!({}));
        let variables =
            serde_json::json!({ "version": "1", "model": "A2", "mine": "x", "new": "z1" });
        assert_eq!(source["variables"], variables);
        assert_eq!(source["modes"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn an_edit_that_the_release_also_makes_is_no_edit_anymore() {
        let same = |yaml: &str| yaml.replace("model: A", "model: B");
        let merged = merge(|yaml| same(yaml), |yaml| same(yaml) + "# release\n");
        assert_eq!(merged.yaml, same(BASE) + "# release\n");
        assert!(merged.kept.is_empty());
    }
}
