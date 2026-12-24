//! Vendor profiles: parsing, inheritance and validation.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use minijinja::Value;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::commands::{CommandError, CommandSet, CommandSource};
use crate::filter::Filter;
use crate::generate::{Pattern, PatternError};
use crate::matcher::{MatchError, Matcher, PatternSource};
use crate::template::{Sample, TemplateError, Templates};

/// Variables that MockNet sets itself.
pub const RESERVED_VARIABLES: [&str; 4] = ["hostname", "device_id", "username", "command"];

const BANNER: &str = "login_banner";
const PAGING_OFF: &str = "paging.disable_output";

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("invalid YAML: {0}")]
    Yaml(String),
    #[error("profile {profile:?} extends {parent:?}, which does not exist")]
    UnknownParent { profile: String, parent: String },
    #[error("profile {0:?} extends itself, directly or through its parents")]
    Cycle(String),
    #[error("two profiles are named {0:?}")]
    DuplicateName(String),
    #[error("profile {profile:?}: {source}")]
    Invalid {
        profile: String,
        source: Box<InvalidProfile>,
    },
    #[error(
        "variables `{first}` and `{second}` can generate the same value, so devices would not be unique; give their patterns different prefixes or lengths"
    )]
    Overlap { first: String, second: String },
}

#[derive(Debug, thiserror::Error)]
pub enum InvalidProfile {
    #[error("`{0}` is missing, and there is no parent profile to take it from")]
    Missing(&'static str),
    #[error("{field} refers to mode {mode:?}, which is not defined")]
    UnknownMode { field: String, mode: String },
    #[error("variable `{0}` is reserved; MockNet sets it")]
    ReservedVariable(String),
    #[error("variable `{name}`: {source}")]
    Variable { name: String, source: PatternError },
    #[error(
        "variables `{0}` and `{1}` can generate the same value; give their patterns different prefixes or lengths"
    )]
    Overlap(String, String),
    #[error("ssh_version must be 1 to 200 printable ASCII characters")]
    SshVersion,
    #[error("ansible_network_os must be one word, such as `cisco.ios.ios`")]
    AnsibleNetworkOs,
    #[error("paging.{0}")]
    Paging(&'static str),
    #[error("pipe keyword {0:?} must be one word")]
    PipeKeyword(String),
    #[error("built-in commands: {0}")]
    BuiltIn(#[from] MatchError),
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error(transparent)]
    Template(#[from] TemplateError),
}

/// A profile as written in YAML. Everything except the name can come from the
/// parent profile instead.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileSource {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    extends: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vendor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    os: Option<String>,
    /// What Ansible calls this platform, such as `cisco.ios.ios`. It is only
    /// used in the Ansible export.
    #[serde(skip_serializing_if = "Option::is_none")]
    ansible_network_os: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ssh_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    login_banner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    initial_mode: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    modes: BTreeMap<String, ModeSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    transitions: Vec<TransitionSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logout_commands: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paging: Option<PagingSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pipes: Option<BTreeMap<String, Filter>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unknown_command: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    variables: BTreeMap<String, VariableSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    commands: Vec<CommandSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct ModeSource {
    prompt: String,
    /// Replaces the profile's `unknown_command` in this mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    unknown_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct TransitionSource {
    from: OneOrMore,
    command: PatternSource,
    to: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
enum OneOrMore {
    One(String),
    More(Vec<String>),
}

impl OneOrMore {
    fn to_vec(&self) -> Vec<String> {
        match self {
            Self::One(item) => vec![item.clone()],
            Self::More(items) => items.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct PagingSource {
    prompt: String,
    default_lines: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    disable_commands: Vec<String>,
    /// A command that takes the page length as its last word; 0 disables paging.
    #[serde(skip_serializing_if = "Option::is_none")]
    length_command: Option<String>,
    /// Template shown when a command turns paging off.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    disable_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
enum VariableSource {
    Value(String),
    Generated(GeneratedSource),
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct GeneratedSource {
    generate: String,
}

impl ProfileSource {
    pub fn from_yaml(yaml: &str) -> Result<Self, ProfileError> {
        serde_saphyr::from_str(yaml).map_err(|e| ProfileError::Yaml(e.to_string()))
    }

    /// Writes the profile the way [`Self::from_yaml`] reads it.
    pub fn to_yaml(&self) -> Result<String, ProfileError> {
        serde_saphyr::to_string(self).map_err(|e| ProfileError::Yaml(e.to_string()))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Name of the parent profile.
    pub fn extends(&self) -> Option<&str> {
        self.extends.as_deref()
    }

    /// This profile's own commands, without the inherited ones.
    pub fn commands(&self) -> &[CommandSource] {
        &self.commands
    }

    /// This profile's own `generate` patterns, by variable.
    pub(crate) fn patterns(&self) -> impl Iterator<Item = (&str, &str)> {
        self.variables
            .iter()
            .filter_map(|(name, variable)| match variable {
                VariableSource::Generated(source) => {
                    Some((name.as_str(), source.generate.as_str()))
                }
                VariableSource::Value(_) => None,
            })
    }

    /// Every text of this profile that a client can see, with its place.
    /// Variables for versions are left out, because they can look like IP
    /// addresses.
    pub(crate) fn texts(&self) -> Vec<(String, &str)> {
        let mut texts = Vec::new();
        let single = [
            ("ssh_version", &self.ssh_version),
            (BANNER, &self.login_banner),
            ("unknown_command", &self.unknown_command),
        ];
        for (place, text) in single {
            texts.extend(text.iter().map(|text| (place.to_owned(), text.as_str())));
        }
        if let Some(paging) = &self.paging {
            texts.push((PAGING_OFF.to_owned(), &paging.disable_output));
        }
        for (name, mode) in &self.modes {
            texts.push((prompt_place(name), &mode.prompt));
            let error = mode.unknown_command.iter();
            texts.extend(error.map(|text| (unknown_place(name), text.as_str())));
        }
        for transition in &self.transitions {
            let place = format!("transition {}", transition.command);
            texts.push((place, &transition.output));
        }
        for (name, variable) in &self.variables {
            let text = match variable {
                VariableSource::Value(value) => value,
                VariableSource::Generated(GeneratedSource { generate }) => generate,
            };
            if !name.contains("version") {
                texts.push((format!("variable `{name}`"), text));
            }
        }
        for command in &self.commands {
            texts.push((format!("command {}", command.r#match), &command.output));
        }
        texts
    }

    /// Fills in what this profile leaves out. Commands are not copied, because
    /// each profile's commands stay a separate resolution level.
    fn inherit(&mut self, parent: &Self) {
        fn fill<T: Clone>(own: &mut Option<T>, parent: &Option<T>) {
            if own.is_none() {
                own.clone_from(parent);
            }
        }
        fn merge<T: Clone>(own: &mut BTreeMap<String, T>, parent: &BTreeMap<String, T>) {
            for (name, value) in parent {
                own.entry(name.clone()).or_insert_with(|| value.clone());
            }
        }
        fill(&mut self.vendor, &parent.vendor);
        fill(&mut self.os, &parent.os);
        fill(&mut self.ansible_network_os, &parent.ansible_network_os);
        fill(&mut self.ssh_version, &parent.ssh_version);
        fill(&mut self.login_banner, &parent.login_banner);
        fill(&mut self.initial_mode, &parent.initial_mode);
        fill(&mut self.logout_commands, &parent.logout_commands);
        fill(&mut self.paging, &parent.paging);
        fill(&mut self.pipes, &parent.pipes);
        fill(&mut self.unknown_command, &parent.unknown_command);
        merge(&mut self.modes, &parent.modes);
        merge(&mut self.variables, &parent.variables);
        // Later transitions give way to earlier ones, so the child's win.
        self.transitions.extend_from_slice(&parent.transitions);
    }
}

/// Commands that change the session. They come after the profile's own
/// commands when a line is resolved.
#[derive(Debug)]
pub(crate) enum Action {
    Enter {
        mode: String,
        /// Name of the template to show.
        output: Option<String>,
    },
    Logout,
    DisablePaging,
}

#[derive(Debug)]
pub(crate) struct Paging {
    pub prompt: String,
    pub default_lines: u32,
    /// Matched against a line without its last word.
    pub length_command: Matcher<()>,
}

/// The commands that one profile defines.
#[derive(Debug, Clone)]
pub(crate) struct Layer {
    pub profile: Arc<str>,
    pub commands: Arc<CommandSet>,
}

/// A vendor template, ready to serve. Shared by all of its devices.
#[derive(Debug)]
pub struct Profile {
    /// Includes everything inherited except commands.
    source: ProfileSource,
    vendor: String,
    os: String,
    initial_mode: String,
    /// This profile's commands, then each parent's, nearest first.
    layers: Vec<Layer>,
    actions: Matcher<Action>,
    paging: Option<Paging>,
    /// Prompts, banner, error text and transition output.
    templates: Templates,
    /// Variables with the same value on every device.
    fixed: BTreeMap<String, String>,
    fixed_values: Value,
    generated: BTreeMap<String, Pattern>,
}

/// Compiles profiles that may extend each other.
pub fn compile_all(
    sources: impl IntoIterator<Item = ProfileSource>,
) -> Result<HashMap<String, Arc<Profile>>, ProfileError> {
    let mut waiting = BTreeMap::new();
    for source in sources {
        let name = source.name.clone();
        if waiting.insert(name.clone(), source).is_some() {
            return Err(ProfileError::DuplicateName(name));
        }
    }
    for source in waiting.values() {
        if let Some(parent) = &source.extends
            && !waiting.contains_key(parent)
        {
            return Err(ProfileError::UnknownParent {
                profile: source.name.clone(),
                parent: parent.clone(),
            });
        }
    }
    let mut compiled: HashMap<String, Arc<Profile>> = HashMap::new();
    while let Some((name, _)) = waiting.first_key_value() {
        // Each pass compiles the profiles whose parent is ready.
        let ready: Vec<String> = waiting
            .values()
            .filter(|source| {
                let parent = source.extends.as_ref();
                parent.is_none_or(|parent| compiled.contains_key(parent))
            })
            .map(|source| source.name.clone())
            .collect();
        if ready.is_empty() {
            return Err(ProfileError::Cycle(name.clone()));
        }
        for name in ready {
            if let Some(source) = waiting.remove(&name) {
                let parent = source.extends.as_ref().and_then(|p| compiled.get(p));
                let profile = Profile::compile(source, parent.map(Arc::as_ref))?;
                compiled.insert(name, Arc::new(profile));
            }
        }
    }
    Ok(compiled)
}

/// Checks that generated values stay unique in a fleet that mixes profiles.
pub fn check_fleet<'a>(
    profiles: impl IntoIterator<Item = &'a Profile>,
) -> Result<(), ProfileError> {
    let mut patterns: BTreeMap<(&str, &str), (&str, &Pattern)> = BTreeMap::new();
    for profile in profiles {
        for (name, pattern) in &profile.generated {
            // The same variable with the same pattern numbers devices the same
            // way in every profile, so those values never meet.
            patterns
                .entry((name, pattern.text()))
                .or_insert((profile.name(), pattern));
        }
    }
    let patterns: Vec<_> = patterns.into_iter().collect();
    for (i, ((name, _), (profile, pattern))) in patterns.iter().enumerate() {
        for ((other_name, _), (other_profile, other)) in &patterns[i + 1..] {
            if pattern.overlaps(other) {
                return Err(ProfileError::Overlap {
                    first: format!("{name}` of profile `{profile}"),
                    second: format!("{other_name}` of profile `{other_profile}"),
                });
            }
        }
    }
    Ok(())
}

impl Profile {
    /// Compiles a profile that has no parent.
    pub fn from_yaml(yaml: &str) -> Result<Self, ProfileError> {
        let source = ProfileSource::from_yaml(yaml)?;
        if let Some(parent) = source.extends {
            return Err(ProfileError::UnknownParent {
                profile: source.name,
                parent,
            });
        }
        Self::compile(source, None)
    }

    fn compile(source: ProfileSource, parent: Option<&Self>) -> Result<Self, ProfileError> {
        let name = source.name.clone();
        Self::build(source, parent).map_err(|source| ProfileError::Invalid {
            profile: name,
            source: Box::new(source),
        })
    }

    /// Tries out every template, inherited ones included, so that a mistake is
    /// reported here and not during an SSH session.
    fn build(mut source: ProfileSource, parent: Option<&Self>) -> Result<Self, InvalidProfile> {
        let commands = std::mem::take(&mut source.commands);
        if let Some(parent) = parent {
            source.inherit(&parent.source);
        }
        let missing = InvalidProfile::Missing;
        let vendor = source.vendor.clone().ok_or(missing("vendor"))?;
        let os = source.os.clone().ok_or(missing("os"))?;
        let initial_mode = source.initial_mode.clone().ok_or(missing("initial_mode"))?;
        let unknown_command = source
            .unknown_command
            .clone()
            .ok_or(missing("unknown_command"))?;

        if let Some(name) = &source.ansible_network_os
            && (name.is_empty() || name.contains(|c: char| c.is_whitespace() || c.is_control()))
        {
            return Err(InvalidProfile::AnsibleNetworkOs);
        }
        check_ssh_version(source.ssh_version.as_deref())?;
        for word in source.pipes.iter().flatten().map(|(word, _)| word) {
            if word.is_empty() || word.contains(|c: char| c.is_whitespace() || c == '|') {
                return Err(InvalidProfile::PipeKeyword(word.clone()));
            }
        }
        let is_mode = |mode: &str| source.modes.contains_key(mode);
        if !is_mode(&initial_mode) {
            return Err(InvalidProfile::UnknownMode {
                field: "initial_mode".into(),
                mode: initial_mode,
            });
        }

        let mut templates = Templates::new()?;
        for (name, mode) in &source.modes {
            templates.add(&prompt_place(name), &mode.prompt)?;
            let error = mode.unknown_command.as_ref().unwrap_or(&unknown_command);
            templates.add(&unknown_place(name), error)?;
        }
        if let Some(banner) = &source.login_banner {
            templates.add(BANNER, banner)?;
        }
        let (actions, mut action_outputs) = build_actions(&source, &mut templates)?;
        if let Some(paging) = &source.paging {
            templates.add(PAGING_OFF, &paging.disable_output)?;
            action_outputs.push(PAGING_OFF.to_owned());
        }
        let paging = source.paging.as_ref().map(build_paging).transpose()?;

        let mut layers = vec![Layer {
            profile: source.name.as_str().into(),
            commands: Arc::new(CommandSet::new(&commands, is_mode)?),
        }];
        layers.extend(parent.into_iter().flat_map(|p| p.layers.iter().cloned()));

        let (fixed, generated) = build_variables(&source.variables)?;
        let profile = Self {
            vendor,
            os,
            initial_mode,
            layers,
            actions,
            paging,
            templates,
            fixed_values: Value::from_pairs(fixed.clone()),
            fixed,
            generated,
            source,
        };

        let mut sample = profile
            .values_for(0, 0, &BTreeMap::new())
            .map_err(|(name, source)| InvalidProfile::Variable { name, source })?;
        sample.insert("hostname".into(), "sample".into());
        sample.insert("device_id".into(), "0".into());
        profile.check(&sample)?;
        for place in action_outputs {
            let mut sample = profile.with_fixed(&sample);
            sample.insert("username".into(), "admin".into());
            profile.templates.check(&place, &sample)?;
        }
        Ok(profile)
    }

    /// Tries out every template with a device's own variables.
    pub(crate) fn check(&self, variables: &Sample) -> Result<(), CommandError> {
        let mut sample = self.with_fixed(variables);
        if self.source.login_banner.is_some() {
            // Shown before the client says who it is, so without a username.
            self.templates.check(BANNER, &sample)?;
        }
        sample.insert("username".into(), "admin".into());
        for layer in &self.layers {
            layer.commands.check(&sample)?;
        }
        for mode in self.source.modes.keys() {
            self.templates.check(&prompt_place(mode), &sample)?;
        }
        sample.insert("command".into(), "show sample".into());
        for mode in self.source.modes.keys() {
            self.templates.check(&unknown_place(mode), &sample)?;
        }
        Ok(())
    }

    /// Adds the variables that every device shares.
    pub(crate) fn with_fixed(&self, variables: &Sample) -> Sample {
        let mut all = self.fixed.clone();
        all.extend(variables.clone());
        all
    }

    pub fn name(&self) -> &str {
        &self.source.name
    }

    pub fn vendor(&self) -> &str {
        &self.vendor
    }

    pub fn os(&self) -> &str {
        &self.os
    }

    /// What Ansible calls this platform, if the profile says so.
    pub fn ansible_network_os(&self) -> Option<&str> {
        self.source.ansible_network_os.as_deref()
    }

    /// Software version the SSH server announces, without the `SSH-2.0-` prefix.
    pub fn ssh_version(&self) -> Option<&str> {
        self.source.ssh_version.as_deref()
    }

    pub(crate) fn initial_mode(&self) -> &str {
        &self.initial_mode
    }

    /// Names of all modes, inherited ones included.
    pub fn modes(&self) -> impl Iterator<Item = &str> {
        self.source.modes.keys().map(String::as_str)
    }

    pub(crate) fn has_mode(&self, mode: &str) -> bool {
        self.source.modes.contains_key(mode)
    }

    pub(crate) fn layers(&self) -> &[Layer] {
        &self.layers
    }

    pub(crate) fn actions(&self) -> &Matcher<Action> {
        &self.actions
    }

    pub(crate) fn paging(&self) -> Option<&Paging> {
        self.paging.as_ref()
    }

    pub(crate) fn pipes(&self) -> Option<&BTreeMap<String, Filter>> {
        self.source.pipes.as_ref()
    }

    /// Names of the variables that differ on every device.
    pub fn generated_variables(&self) -> impl Iterator<Item = &str> {
        self.generated.keys().map(String::as_str)
    }

    pub(crate) fn fixed(&self) -> &BTreeMap<String, String> {
        &self.fixed
    }

    pub(crate) fn fixed_values(&self) -> &Value {
        &self.fixed_values
    }

    /// Generates the values of one device, except those it overrides. On
    /// failure, names the variable.
    pub(crate) fn values_for(
        &self,
        seed: u64,
        id: u32,
        overrides: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, (String, PatternError)> {
        let mut values = overrides.clone();
        for (name, pattern) in &self.generated {
            if !values.contains_key(name) {
                let value = pattern.generate(seed, name, id);
                values.insert(name.clone(), value.map_err(|e| (name.clone(), e))?);
            }
        }
        Ok(values)
    }

    pub(crate) fn prompt(&self, mode: &str, variables: &[Value]) -> Result<String, TemplateError> {
        self.render(&prompt_place(mode), variables)
    }

    /// The error for an unknown command, or nothing if the mode accepts any.
    pub(crate) fn unknown_command(
        &self,
        mode: &str,
        variables: &[Value],
    ) -> Result<String, TemplateError> {
        self.render(&unknown_place(mode), variables)
    }

    pub(crate) fn login_banner(
        &self,
        variables: &[Value],
    ) -> Option<Result<String, TemplateError>> {
        self.source.login_banner.as_ref()?;
        Some(self.render(BANNER, variables))
    }

    /// What a command that turns paging off prints, if anything.
    pub(crate) fn paging_off(&self, variables: &[Value]) -> Result<String, TemplateError> {
        if self.source.paging.is_none() {
            return Ok(String::new());
        }
        self.render(PAGING_OFF, variables)
    }

    /// Renders one of the profile's own templates by name.
    pub(crate) fn render(&self, place: &str, variables: &[Value]) -> Result<String, TemplateError> {
        self.templates.render(place, variables.iter().cloned())
    }
}

fn prompt_place(mode: &str) -> String {
    format!("prompt of mode {mode:?}")
}

fn unknown_place(mode: &str) -> String {
    format!("unknown_command in mode {mode:?}")
}

fn check_ssh_version(version: Option<&str>) -> Result<(), InvalidProfile> {
    let valid = version.is_none_or(|version| {
        let printable = version.bytes().all(|b| b.is_ascii_graphic() || b == b' ');
        !version.is_empty() && version.len() <= 200 && printable
    });
    valid.then_some(()).ok_or(InvalidProfile::SshVersion)
}

/// Also returns the names of the templates that transitions show.
fn build_actions(
    source: &ProfileSource,
    templates: &mut Templates,
) -> Result<(Matcher<Action>, Vec<String>), InvalidProfile> {
    let mut actions = Matcher::default();
    let mut outputs = Vec::new();
    for (index, transition) in source.transitions.iter().enumerate() {
        let place = format!("transition {} ({})", index + 1, transition.command);
        let from = transition.from.to_vec();
        for mode in from.iter().chain([&transition.to]) {
            if !source.modes.contains_key(mode) {
                return Err(InvalidProfile::UnknownMode {
                    field: place,
                    mode: mode.clone(),
                });
            }
        }
        let output = if transition.output.is_empty() {
            None
        } else {
            templates.add(&place, &transition.output)?;
            outputs.push(place.clone());
            Some(place)
        };
        let action = Action::Enter {
            mode: transition.to.clone(),
            output,
        };
        actions.add_fallback(&transition.command, Some(from), action)?;
    }
    let default_logout = ["exit".to_owned()];
    let logout = source.logout_commands.as_deref();
    for command in logout.unwrap_or(&default_logout) {
        actions.add_fallback(&command.as_str().into(), None, Action::Logout)?;
    }
    for command in source.paging.iter().flat_map(|p| &p.disable_commands) {
        actions.add_fallback(&command.as_str().into(), None, Action::DisablePaging)?;
    }
    Ok((actions, outputs))
}

fn build_paging(source: &PagingSource) -> Result<Paging, InvalidProfile> {
    if source.prompt.is_empty() || source.prompt.contains(char::is_control) {
        return Err(InvalidProfile::Paging("prompt must be one line of text"));
    }
    if source.default_lines < 2 {
        return Err(InvalidProfile::Paging("default_lines must be at least 2"));
    }
    let mut length_command = Matcher::default();
    if let Some(command) = &source.length_command {
        length_command.add(&command.as_str().into(), None, ())?;
    }
    Ok(Paging {
        prompt: source.prompt.clone(),
        default_lines: source.default_lines,
        length_command,
    })
}

type Variables = (BTreeMap<String, String>, BTreeMap<String, Pattern>);

fn build_variables(
    sources: &BTreeMap<String, VariableSource>,
) -> Result<Variables, InvalidProfile> {
    let mut fixed = BTreeMap::new();
    let mut generated: BTreeMap<String, Pattern> = BTreeMap::new();
    for (name, variable) in sources {
        if RESERVED_VARIABLES.contains(&name.as_str()) {
            return Err(InvalidProfile::ReservedVariable(name.clone()));
        }
        match variable {
            VariableSource::Value(value) => {
                fixed.insert(name.clone(), value.clone());
            }
            VariableSource::Generated(GeneratedSource { generate }) => {
                let pattern =
                    Pattern::parse(generate).map_err(|source| InvalidProfile::Variable {
                        name: name.clone(),
                        source,
                    })?;
                // Otherwise one device's `serial` could be another's `asset`.
                if let Some((other, _)) = generated.iter().find(|(_, p)| p.overlaps(&pattern)) {
                    return Err(InvalidProfile::Overlap(other.clone(), name.clone()));
                }
                generated.insert(name.clone(), pattern);
            }
        }
    }
    Ok((fixed, generated))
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

    /// Loads something wrong and returns the message shown to the author.
    fn error(extra: &str) -> String {
        load(extra).unwrap_err().to_string()
    }

    fn compile(sources: &[&str]) -> Result<HashMap<String, Arc<Profile>>, ProfileError> {
        compile_all(sources.iter().map(|y| ProfileSource::from_yaml(y).unwrap()))
    }

    #[test]
    fn built_in_profiles_load() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../profiles");
        let sources = std::fs::read_dir(folder).unwrap().map(|entry| {
            let yaml = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            ProfileSource::from_yaml(&yaml).unwrap()
        });
        let profiles = compile_all(sources).unwrap();
        check_fleet(profiles.values().map(Arc::as_ref)).unwrap();
        assert_eq!(profiles["cisco-ios"].vendor(), "Cisco");
        assert_eq!(profiles["cisco-ios"].os(), "IOS");
        assert_eq!(
            profiles["cisco-ios"].ansible_network_os(),
            Some("cisco.ios.ios")
        );
        assert_eq!(profiles["mynewos"].ansible_network_os(), None);
        assert_eq!(profiles["mynewos-edge"].vendor(), "MyNewCo", "inherited");
    }

    #[test]
    fn template_errors_are_caught_on_load() {
        for bad in [
            "{{ oops",
            "{{ typo }}",
            "{% if false %}{{ typo }}{% endif %}",
        ] {
            let message = error(&format!("commands: [{{ match: show x, output: '{bad}' }}]"));
            assert!(message.contains("show x"), "{bad}: {message}");
        }
        let everywhere = [
            "login_banner: '{{ typo }}'",
            "login_banner: 'Hello {{ username }}'",
            "paging: { prompt: more, default_lines: 24, disable_output: '{{ typo }}' }",
            "transitions: [{ from: main, command: x, to: main, output: '{{ typo }}' }]",
        ];
        for bad in everywhere {
            assert!(error(bad).contains("is not defined"), "{bad}");
        }
    }

    #[test]
    fn templates_may_use_logic_and_reserved_variables() {
        load(
            r"
commands:
  - match: show x
    output: '{% for i in range(3) %}{{ loop.index }} {{ hostname }} {{ device_id | int + i }} {{ username }}{% endfor %}'
",
        )
        .unwrap();
    }

    #[test]
    fn duplicate_commands_are_rejected_after_normalizing() {
        let message =
            error("commands: [{ match: show x, output: a }, { match: ' show   x ', output: b }]");
        assert!(message.contains("defined twice"), "{message}");
    }

    #[test]
    fn unknown_modes_and_fields_are_rejected() {
        for bad in [
            "transitions: [{ from: main, command: x, to: missing }]",
            "transitions: [{ from: [main, missing], command: x, to: main }]",
            "commands: [{ match: x, output: '', modes: [missing] }]",
        ] {
            assert!(error(bad).contains("\"missing\""), "{bad}");
        }
        assert!(matches!(load("comands: []"), Err(ProfileError::Yaml(_))));
    }

    #[test]
    fn bad_variables_are_rejected() {
        assert!(error("variables: { serial: { generate: FIXED } }").contains("`serial`"));
        for name in RESERVED_VARIABLES {
            assert!(error(&format!("variables: {{ {name}: x }}")).contains("reserved"));
        }
        let message = error("variables: { a: { generate: 'X####' }, b: { generate: 'X##@@' } }");
        assert!(message.contains("same value"), "{message}");
        let message = error(
            "variables: { port: x }\ncommands: [{ match: { regex: 'p (?P<port>.+)' }, output: '' }]",
        );
        assert!(message.contains("already the name"), "{message}");
    }

    #[test]
    fn other_settings_are_checked() {
        assert!(error("ssh_version: \"a\\r\\nb\"").contains("ssh_version"));
        assert!(error("ansible_network_os: a b").contains("one word"));
        assert!(error("pipes: { 'a b': include }").contains("one word"));
        assert!(error("paging: { prompt: \"a\\nb\", default_lines: 24 }").contains("one line"));
        assert!(error("paging: { prompt: more, default_lines: 0 }").contains("at least"));
    }

    #[test]
    fn a_profile_survives_being_written_and_read() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../profiles");
        for entry in std::fs::read_dir(folder).unwrap() {
            let yaml = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            let source = ProfileSource::from_yaml(&yaml).unwrap();
            let copy = ProfileSource::from_yaml(&source.to_yaml().unwrap()).unwrap();
            assert_eq!(format!("{source:?}"), format!("{copy:?}"));
        }
        let awkward = [
            "96",
            "1.10",
            "true",
            "null",
            "~",
            "",
            " a ",
            "a\n",
            "a\n\n",
            "  a\n b\n",
            "\n a",
            "a: b # c",
            "{{ x }}",
            "\u{1b}[0m",
            "- x",
            "a\r\nb",
            "tab\tx",
            "a \nb \n",
            "'\"",
        ];
        for text in awkward {
            let mut source = ProfileSource::from_yaml(MINIMAL).unwrap();
            source.unknown_command = Some(text.into());
            source.variables = [("v".to_owned(), VariableSource::Value(text.into()))].into();
            let yaml = source.to_yaml().unwrap();
            let copy = ProfileSource::from_yaml(&yaml).unwrap();
            assert_eq!(format!("{source:?}"), format!("{copy:?}"), "{yaml}");
        }
    }

    #[test]
    fn a_child_only_states_its_differences() {
        let child = "{ name: child, extends: test, os: ChildOS, variables: { v: child } }";
        let parent = format!(
            "{MINIMAL}variables: {{ v: parent }}\ncommands: [{{ match: show v, output: '{{{{ v }}}}' }}]"
        );
        let profiles = compile(&[child, &parent]).unwrap();
        let child = &profiles["child"];
        assert_eq!((child.vendor(), child.os()), ("Test", "ChildOS"));
        assert_eq!(child.fixed["v"], "child");
        let names: Vec<_> = child.layers().iter().map(|l| l.profile.as_ref()).collect();
        assert_eq!(names, ["child", "test"]);
    }

    #[test]
    fn broken_families_are_rejected() {
        let missing = compile(&["{ name: a, extends: b }"]).unwrap_err();
        assert!(matches!(missing, ProfileError::UnknownParent { .. }));
        let cycle = compile(&["{ name: a, extends: b }", "{ name: b, extends: a }"]).unwrap_err();
        assert!(matches!(cycle, ProfileError::Cycle(_)));
        let twice = compile(&[MINIMAL, MINIMAL]).unwrap_err();
        assert!(matches!(twice, ProfileError::DuplicateName(_)));
        let incomplete = compile(&["{ name: a }"]).unwrap_err();
        assert!(incomplete.to_string().contains("`vendor` is missing"));
    }

    #[test]
    fn a_mixed_fleet_must_keep_values_unique() {
        let profile = |name: &str, variable: &str, pattern: &str| {
            let yaml = MINIMAL.replace("name: test", &format!("name: {name}"));
            let variables = format!("variables: {{ {variable}: {{ generate: '{pattern}' }} }}");
            Profile::from_yaml(&format!("{yaml}{variables}")).unwrap()
        };
        let a = profile("a", "serial", "X####");
        check_fleet([&a, &profile("b", "serial", "X####")]).unwrap();
        check_fleet([&a, &profile("b", "serial", "Y####")]).unwrap();
        assert!(check_fleet([&a, &profile("b", "asset", "X####")]).is_err());
        assert!(check_fleet([&a, &profile("b", "serial", "X@@@@")]).is_err());
    }
}
