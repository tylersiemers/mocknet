//! Devices: a shared profile plus each device's own differences.

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, RwLock};

use minijinja::Value;

use crate::commands::{CommandError, CommandSet, CommandSource};
use crate::generate::PatternError;
use crate::profile::{Profile, RESERVED_VARIABLES};
use crate::template::{TemplateError, end_with_newline};

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("device {hostname:?}, variable `{variable}`: {source}")]
    Variable {
        hostname: String,
        variable: String,
        source: PatternError,
    },
    #[error("device {hostname:?}: variable `{variable}` is reserved; MockNet sets it")]
    ReservedVariable { hostname: String, variable: String },
    #[error("device {hostname:?}: {source}")]
    Command {
        hostname: String,
        source: CommandError,
    },
}

/// What a client must present to log in.
#[derive(Clone, PartialEq, Eq)]
pub enum Credentials {
    /// Any username with any password or key.
    AcceptAny,
    Password {
        username: String,
        password: String,
    },
}

impl Credentials {
    pub fn accepts_password(&self, user: &str, secret: &str) -> bool {
        match self {
            Self::AcceptAny => true,
            Self::Password { username, password } => user == username && secret == password,
        }
    }

    pub fn accepts_any_key(&self) -> bool {
        matches!(self, Self::AcceptAny)
    }
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::AcceptAny => "AcceptAny",
            Self::Password { .. } => "Password(..)",
        })
    }
}

/// Everything needed to create a [`Device`].
#[derive(Debug, Clone)]
pub struct DeviceSpec {
    pub id: u32,
    pub hostname: String,
    pub credentials: Credentials,
    /// Replace the profile's variables, or add new ones.
    pub variables: BTreeMap<String, String>,
    /// Take precedence over the profile's commands.
    pub commands: Vec<CommandSource>,
}

/// One simulated device.
#[derive(Debug)]
pub struct Device {
    id: u32,
    hostname: String,
    credentials: Credentials,
    profile: Arc<Profile>,
    /// Only the variables that differ from the profile's fixed ones.
    variables: Value,
    commands: Option<Box<CommandSet>>,
}

impl Device {
    pub fn new(seed: u64, spec: DeviceSpec, profile: Arc<Profile>) -> Result<Self, DeviceError> {
        let hostname = spec.hostname;
        for name in RESERVED_VARIABLES {
            if spec.variables.contains_key(name) {
                return Err(DeviceError::ReservedVariable {
                    hostname,
                    variable: name.to_owned(),
                });
            }
        }
        let mut variables =
            profile
                .values_for(seed, spec.id, &spec.variables)
                .map_err(|(variable, source)| DeviceError::Variable {
                    hostname: hostname.clone(),
                    variable,
                    source,
                })?;
        variables.insert("hostname".into(), hostname.clone());
        variables.insert("device_id".into(), spec.id.to_string());

        let command_error = |source| DeviceError::Command {
            hostname: hostname.clone(),
            source,
        };
        // The profile was already tried out with its own variables.
        if !spec.variables.is_empty() {
            profile.check(&variables).map_err(command_error)?;
        }
        let commands = if spec.commands.is_empty() {
            None
        } else {
            let commands = CommandSet::new(&spec.commands, |mode| profile.has_mode(mode))
                .map_err(command_error)?;
            let mut sample = profile.with_fixed(&variables);
            sample.insert("username".into(), "admin".into());
            commands.check(&sample).map_err(command_error)?;
            Some(Box::new(commands))
        };
        Ok(Self {
            id: spec.id,
            hostname,
            credentials: spec.credentials,
            profile,
            variables: Value::from_pairs(variables),
            commands,
        })
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn hostname(&self) -> &str {
        &self.hostname
    }

    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// The value a template would see for a variable.
    pub fn variable(&self, name: &str) -> Option<String> {
        self.variables()
            .iter()
            .filter_map(|values| values.get_attr(name).ok())
            .find(|value| !value.is_undefined())
            .map(|value| value.to_string())
    }

    /// Every variable a template would see, except `username` and `command`.
    pub fn all_variables(&self) -> BTreeMap<String, String> {
        let mut all = self.profile.fixed().clone();
        if let Ok(names) = self.variables.try_iter() {
            all.extend(names.filter_map(|name| {
                let value = self.variables.get_item(&name).ok()?;
                Some((name.to_string(), value.to_string()))
            }));
        }
        all
    }

    /// Text to show before login, if the profile has any.
    pub fn login_banner(&self) -> Option<Result<String, TemplateError>> {
        let banner = self.profile.login_banner(&self.variables())?;
        Some(banner.map(end_with_newline))
    }

    pub(crate) fn commands(&self) -> Option<&CommandSet> {
        self.commands.as_deref()
    }

    /// Variable maps for rendering; earlier ones win.
    pub(crate) fn variables(&self) -> [Value; 2] {
        [self.variables.clone(), self.profile.fixed_values().clone()]
    }
}

/// A device whose settings can be replaced while sessions are open. Each new
/// command uses the settings of that moment.
#[derive(Debug)]
pub struct LiveDevice(RwLock<Arc<Device>>);

impl LiveDevice {
    pub fn new(device: Arc<Device>) -> Self {
        Self(RwLock::new(device))
    }

    pub fn get(&self) -> Arc<Device> {
        Arc::clone(&self.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn set(&self, device: Arc<Device>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = device;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(
        variables: &[(&str, &str)],
        commands: &[(&str, &str)],
    ) -> Result<Device, DeviceError> {
        let profile = Profile::from_yaml(
            r#"
name: test
vendor: Test
os: TestOS
initial_mode: main
modes: { main: { prompt: "{{ hostname }}>" } }
unknown_command: ""
variables: { slots: "4" }
commands: [{ match: show slots, output: "{{ 12 // (slots | int) }}" }]
"#,
        )
        .unwrap();
        let spec = DeviceSpec {
            id: 1,
            hostname: "one".into(),
            credentials: Credentials::AcceptAny,
            variables: variables
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
            commands: commands
                .iter()
                .map(|(command, output)| CommandSource {
                    r#match: (*command).into(),
                    output: (*output).into(),
                    raw: false,
                    modes: None,
                })
                .collect(),
        };
        Device::new(1, spec, Arc::new(profile))
    }

    #[test]
    fn mistakes_are_caught_before_a_client_connects() {
        assert!(device(&[("extra", "x")], &[("show x", "{{ extra }}")]).is_ok());
        assert!(matches!(
            device(&[], &[("show x", "{{ extra }}")]),
            Err(DeviceError::Command { .. })
        ));
        assert!(matches!(
            device(&[("hostname", "x")], &[]),
            Err(DeviceError::ReservedVariable { .. })
        ));
        assert!(
            device(&[("slots", "many")], &[]).is_err(),
            "breaks a profile command"
        );
    }

    #[test]
    fn all_variables_include_shared_and_own_ones() {
        let device = device(&[("extra", "x")], &[]).unwrap();
        let expected = [
            ("device_id", "1"),
            ("extra", "x"),
            ("hostname", "one"),
            ("slots", "4"),
        ];
        let expected = expected.map(|(name, value)| (name.into(), value.into()));
        assert_eq!(device.all_variables(), BTreeMap::from(expected));
    }

    #[test]
    fn password_credentials_must_match_exactly() {
        let credentials = Credentials::Password {
            username: "admin".into(),
            password: "secret".into(),
        };
        assert!(credentials.accepts_password("admin", "secret"));
        assert!(!credentials.accepts_password("admin", "Secret"));
        assert!(!credentials.accepts_password("root", "secret"));
        assert!(!credentials.accepts_any_key());
        assert!(!format!("{credentials:?}").contains("secret"));
    }
}
