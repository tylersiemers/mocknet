//! Vendor profiles: parsing, validation and template compilation.

use std::collections::{BTreeMap, HashMap, HashSet};

use minijinja::{Environment, UndefinedBehavior};
use serde::Deserialize;

use crate::generate::{Pattern, PatternError};

/// Identity used to try out every template while a profile loads.
const SAMPLE_HOSTNAME: &str = "sample";

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("invalid YAML: {0}")]
    Yaml(String),
    #[error("{field} refers to mode {mode:?}, which is not defined")]
    UnknownMode { field: String, mode: String },
    #[error("command {0:?} is defined twice")]
    DuplicateCommand(String),
    #[error("a command has an empty match")]
    EmptyMatch,
    #[error("variable `hostname` is reserved; it comes from the device")]
    ReservedVariable,
    #[error("variable `{name}`: {source}")]
    Variable { name: String, source: PatternError },
    #[error("template error in {place}: {message}")]
    Template { place: String, message: String },
    #[error("ssh_version must be 1 to 200 printable ASCII characters")]
    SshVersion,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    name: String,
    vendor: String,
    os: String,
    #[serde(default)]
    ssh_version: Option<String>,
    initial_mode: String,
    modes: BTreeMap<String, RawMode>,
    #[serde(default)]
    transitions: Vec<RawTransition>,
    #[serde(default)]
    paging: Option<RawPaging>,
    unknown_command: String,
    #[serde(default)]
    variables: BTreeMap<String, RawVariable>,
    #[serde(default)]
    commands: Vec<RawCommand>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMode {
    prompt: String,
}

/// Checked when the profile loads, but not acted on until milestone 2.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTransition {
    from: String,
    #[allow(dead_code)]
    command: String,
    to: String,
}

/// Only `disable_commands` has an effect until milestone 2.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPaging {
    #[allow(dead_code)]
    prompt: String,
    #[allow(dead_code)]
    default_lines: u32,
    #[serde(default)]
    disable_commands: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawVariable {
    Value(String),
    Generated(RawGenerated),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGenerated {
    generate: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    r#match: String,
    output: String,
    #[serde(default)]
    raw: bool,
}

#[derive(Debug)]
enum Variable {
    Value(String),
    Generated(Pattern),
}

#[derive(Debug)]
enum Output {
    Raw(String),
    /// Name of a compiled template in [`Profile::templates`].
    Template(String),
}

/// A vendor template, ready to serve. Shared by all of its devices.
#[derive(Debug)]
pub struct Profile {
    name: String,
    vendor: String,
    os: String,
    ssh_version: Option<String>,
    initial_mode: String,
    unknown_command: String,
    paging_commands: HashSet<String>,
    variables: BTreeMap<String, Variable>,
    commands: HashMap<String, Output>,
    templates: Environment<'static>,
    ignored: Vec<&'static str>,
}

impl Profile {
    /// Parses a profile and tries out every template, so that a mistake is
    /// reported here and not during an SSH session.
    pub fn from_yaml(yaml: &str) -> Result<Self, ProfileError> {
        let raw: RawProfile =
            serde_saphyr::from_str(yaml).map_err(|e| ProfileError::Yaml(e.to_string()))?;

        let check_mode = |field: &str, mode: &str| {
            if raw.modes.contains_key(mode) {
                Ok(())
            } else {
                Err(ProfileError::UnknownMode {
                    field: field.to_owned(),
                    mode: mode.to_owned(),
                })
            }
        };
        check_mode("initial_mode", &raw.initial_mode)?;
        for transition in &raw.transitions {
            check_mode("a transition", &transition.from)?;
            check_mode("a transition", &transition.to)?;
        }
        if let Some(version) = &raw.ssh_version {
            let printable = version.bytes().all(|b| b.is_ascii_graphic() || b == b' ');
            if version.is_empty() || version.len() > 200 || !printable {
                return Err(ProfileError::SshVersion);
            }
        }

        let mut ignored = Vec::new();
        if !raw.transitions.is_empty() {
            ignored.push("transitions");
        }
        if raw.paging.is_some() {
            ignored.push("paging.prompt");
            ignored.push("paging.default_lines");
        }

        let mut templates = Environment::new();
        templates.set_undefined_behavior(UndefinedBehavior::Strict);
        let mut add_template = |place: String, source: String| {
            templates
                .add_template_owned(place.clone(), source)
                .map_err(|e| template_error(&place, &e))
        };
        for (name, mode) in raw.modes {
            add_template(prompt_template(&name), mode.prompt)?;
        }
        let mut commands = HashMap::new();
        for command in raw.commands {
            let key = normalize(&command.r#match);
            if key.is_empty() {
                return Err(ProfileError::EmptyMatch);
            }
            let output = if command.raw {
                Output::Raw(command.output)
            } else {
                let place = format!("command {key:?}");
                add_template(place.clone(), command.output)?;
                Output::Template(place)
            };
            if commands.insert(key.clone(), output).is_some() {
                return Err(ProfileError::DuplicateCommand(key));
            }
        }

        let mut variables = BTreeMap::new();
        for (name, variable) in raw.variables {
            if name == "hostname" {
                return Err(ProfileError::ReservedVariable);
            }
            let variable = match variable {
                RawVariable::Value(value) => Variable::Value(value),
                RawVariable::Generated(generated) => {
                    Variable::Generated(Pattern::parse(&generated.generate).map_err(|source| {
                        ProfileError::Variable {
                            name: name.clone(),
                            source,
                        }
                    })?)
                }
            };
            variables.insert(name, variable);
        }

        let profile = Self {
            name: raw.name,
            vendor: raw.vendor,
            os: raw.os,
            ssh_version: raw.ssh_version,
            initial_mode: raw.initial_mode,
            unknown_command: raw.unknown_command,
            paging_commands: raw
                .paging
                .iter()
                .flat_map(|paging| &paging.disable_commands)
                .map(|command| normalize(command))
                .collect(),
            variables,
            commands,
            templates,
            ignored,
        };

        let sample = profile
            .variables_for(0, 0, SAMPLE_HOSTNAME)
            .map_err(|(name, source)| ProfileError::Variable { name, source })?;
        for (place, template) in profile.templates.templates() {
            template
                .render(&sample)
                .map_err(|e| template_error(place, &e))?;
        }
        Ok(profile)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn vendor(&self) -> &str {
        &self.vendor
    }

    pub fn os(&self) -> &str {
        &self.os
    }

    /// Software version the SSH server announces, without the `SSH-2.0-` prefix.
    pub fn ssh_version(&self) -> Option<&str> {
        self.ssh_version.as_deref()
    }

    /// Settings that are valid but have no effect yet.
    pub fn ignored_settings(&self) -> &[&'static str] {
        &self.ignored
    }

    pub(crate) fn initial_mode(&self) -> &str {
        &self.initial_mode
    }

    pub(crate) fn unknown_command(&self) -> &str {
        &self.unknown_command
    }

    pub(crate) fn disables_paging(&self, command: &str) -> bool {
        self.paging_commands.contains(command)
    }

    /// Works out the variables of one device. On failure, names the variable.
    pub(crate) fn variables_for(
        &self,
        seed: u64,
        id: u32,
        hostname: &str,
    ) -> Result<BTreeMap<String, String>, (String, PatternError)> {
        let mut values = BTreeMap::from([("hostname".to_owned(), hostname.to_owned())]);
        for (name, variable) in &self.variables {
            let value = match variable {
                Variable::Value(value) => value.clone(),
                Variable::Generated(pattern) => pattern
                    .generate(seed, name, id)
                    .map_err(|e| (name.clone(), e))?,
            };
            values.insert(name.clone(), value);
        }
        Ok(values)
    }

    pub(crate) fn prompt(
        &self,
        mode: &str,
        variables: &BTreeMap<String, String>,
    ) -> Result<String, minijinja::Error> {
        self.render(&prompt_template(mode), variables)
    }

    /// Output of a normalized command, or `None` if the profile lacks it.
    pub(crate) fn command_output(
        &self,
        command: &str,
        variables: &BTreeMap<String, String>,
    ) -> Option<Result<String, minijinja::Error>> {
        Some(match self.commands.get(command)? {
            Output::Raw(text) => Ok(text.clone()),
            Output::Template(name) => self.render(name, variables),
        })
    }

    fn render(
        &self,
        name: &str,
        variables: &BTreeMap<String, String>,
    ) -> Result<String, minijinja::Error> {
        self.templates.get_template(name)?.render(variables)
    }
}

/// Trims a command and collapses runs of whitespace.
pub(crate) fn normalize(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn prompt_template(mode: &str) -> String {
    format!("prompt of mode {mode:?}")
}

fn template_error(place: &str, error: &minijinja::Error) -> ProfileError {
    ProfileError::Template {
        place: place.to_owned(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
name: test
vendor: Test
os: TestOS
initial_mode: main
modes:
  main: { prompt: "{{ hostname }}#" }
unknown_command: "nope"
"#;

    fn load(extra: &str) -> Result<Profile, ProfileError> {
        Profile::from_yaml(&format!("{MINIMAL}{extra}"))
    }

    #[test]
    fn built_in_cisco_profile_loads() {
        let profile = Profile::from_yaml(include_str!("../../../profiles/cisco-ios.yaml")).unwrap();
        assert_eq!(profile.name(), "cisco-ios");
        assert_eq!(profile.vendor(), "Cisco");
        assert_eq!(profile.os(), "IOS");
    }

    #[test]
    fn template_syntax_error_is_caught_on_load() {
        let error = load("commands: [{ match: show x, output: '{{ oops' }]").unwrap_err();
        assert!(matches!(error, ProfileError::Template { .. }), "{error}");
        assert!(error.to_string().contains("show x"), "{error}");
    }

    #[test]
    fn undefined_variable_is_caught_on_load() {
        let error = load("commands: [{ match: show x, output: '{{ typo }}' }]").unwrap_err();
        assert!(matches!(error, ProfileError::Template { .. }), "{error}");
    }

    #[test]
    fn raw_output_may_contain_template_syntax() {
        let profile =
            load("commands: [{ match: show x, raw: true, output: '{{ literal {%' }]").unwrap();
        let output = profile.command_output("show x", &BTreeMap::new());
        assert_eq!(output.unwrap().unwrap(), "{{ literal {%");
    }

    #[test]
    fn duplicate_commands_are_rejected_after_normalizing() {
        let error =
            load("commands: [{ match: show x, output: a }, { match: ' show   x ', output: b }]")
                .unwrap_err();
        assert!(matches!(error, ProfileError::DuplicateCommand(_)));
    }

    #[test]
    fn unknown_modes_and_fields_are_rejected() {
        assert!(matches!(
            load("transitions: [{ from: main, command: x, to: missing }]"),
            Err(ProfileError::UnknownMode { .. })
        ));
        assert!(matches!(load("comands: []"), Err(ProfileError::Yaml(_))));
    }

    #[test]
    fn bad_variables_are_rejected() {
        assert!(matches!(
            load("variables: { serial: { generate: FIXED } }"),
            Err(ProfileError::Variable { .. })
        ));
        assert!(matches!(
            load("variables: { hostname: x }"),
            Err(ProfileError::ReservedVariable)
        ));
    }

    #[test]
    fn ssh_version_cannot_break_the_protocol_line() {
        assert!(matches!(
            load("ssh_version: \"a\\r\\nb\""),
            Err(ProfileError::SshVersion)
        ));
    }
}
