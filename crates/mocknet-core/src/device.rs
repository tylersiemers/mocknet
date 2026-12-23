//! Devices, and the command-line state of a client logged in to one.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::generate::PatternError;
use crate::profile::{Profile, normalize};

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("device {hostname:?}, variable `{variable}`: {source}")]
    Variable {
        hostname: String,
        variable: String,
        source: PatternError,
    },
    #[error("device {hostname:?}: {message}")]
    Template { hostname: String, message: String },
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
}

/// One simulated device: a shared profile plus its own differences.
#[derive(Debug)]
pub struct Device {
    id: u32,
    credentials: Credentials,
    profile: Arc<Profile>,
    variables: BTreeMap<String, String>,
}

impl Device {
    pub fn new(seed: u64, spec: DeviceSpec, profile: Arc<Profile>) -> Result<Self, DeviceError> {
        let variables = profile
            .variables_for(seed, spec.id, &spec.hostname)
            .map_err(|(variable, source)| DeviceError::Variable {
                hostname: spec.hostname.clone(),
                variable,
                source,
            })?;
        Ok(Self {
            id: spec.id,
            credentials: spec.credentials,
            profile,
            variables,
        })
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn hostname(&self) -> &str {
        self.variables.get("hostname").map_or("", String::as_str)
    }

    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    fn error(&self, error: &minijinja::Error) -> DeviceError {
        DeviceError::Template {
            hostname: self.hostname().to_owned(),
            message: error.to_string(),
        }
    }
}

/// What the client sees after sending a line.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Show this text, which is empty or ends in a newline, then a new prompt.
    Output(String),
    /// End the session.
    Exit,
}

/// The command-line state of one login.
#[derive(Debug)]
pub struct Session {
    device: Arc<Device>,
    mode: String,
}

impl Session {
    pub fn new(device: Arc<Device>) -> Self {
        let mode = device.profile.initial_mode().to_owned();
        Self { device, mode }
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn prompt(&self) -> Result<String, DeviceError> {
        self.device
            .profile
            .prompt(&self.mode, &self.device.variables)
            .map_err(|e| self.device.error(&e))
    }

    /// Resolves one line: the profile first, then built-ins, then the
    /// profile's unknown-command error.
    pub fn run(&self, line: &str) -> Result<Step, DeviceError> {
        let profile = &self.device.profile;
        let command = normalize(line);
        let text = if command.is_empty() {
            String::new()
        } else if let Some(output) = profile.command_output(&command, &self.device.variables) {
            output.map_err(|e| self.device.error(&e))?
        } else if command == "exit" {
            return Ok(Step::Exit);
        } else if profile.disables_paging(&command) {
            String::new()
        } else {
            profile.unknown_command().to_owned()
        };
        Ok(Step::Output(end_with_newline(text)))
    }
}

fn end_with_newline(mut text: String) -> String {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: u32, credentials: Credentials) -> Session {
        let profile = Profile::from_yaml(include_str!("../../../profiles/cisco-ios.yaml")).unwrap();
        let spec = DeviceSpec {
            id,
            hostname: format!("sw-{id}"),
            credentials,
        };
        Session::new(Arc::new(Device::new(1, spec, Arc::new(profile)).unwrap()))
    }

    fn output(session: &Session, line: &str) -> String {
        match session.run(line).unwrap() {
            Step::Output(text) => text,
            Step::Exit => panic!("{line:?} ended the session"),
        }
    }

    #[test]
    fn show_version_is_rendered_for_the_device() {
        let session = session(1, Credentials::AcceptAny);
        let text = output(&session, "show version");
        assert!(text.contains("sw-1 uptime is"), "{text}");
        assert!(text.contains("Processor board ID FOC"), "{text}");
        assert!(!text.contains("{{"), "{text}");
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn devices_differ_but_are_repeatable() {
        let text = |id| output(&session(id, Credentials::AcceptAny), "show inventory");
        assert_eq!(text(1), text(1));
        assert_ne!(text(1), text(2));
    }

    #[test]
    fn whitespace_is_ignored_when_matching() {
        let session = session(1, Credentials::AcceptAny);
        assert_eq!(
            output(&session, "  show \t version "),
            output(&session, "show version")
        );
    }

    #[test]
    fn prompt_uses_the_initial_mode() {
        assert_eq!(
            session(1, Credentials::AcceptAny).prompt().unwrap(),
            "sw-1#"
        );
    }

    #[test]
    fn built_ins_and_unknown_commands() {
        let session = session(1, Credentials::AcceptAny);
        assert_eq!(output(&session, ""), "");
        assert_eq!(output(&session, "terminal length 0"), "");
        assert_eq!(output(&session, "terminal width 511"), "");
        assert_eq!(
            output(&session, "show nonsense"),
            "% Invalid input detected at '^' marker.\n"
        );
        assert_eq!(session.run(" exit ").unwrap(), Step::Exit);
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
