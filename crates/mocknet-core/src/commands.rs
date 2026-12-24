//! The commands of one resolution level: a profile's own, or a device's.

use minijinja::Value;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::matcher::{Accept, Lookup, MatchError, Matcher, PatternSource, capture_names};
use crate::template::{Sample, TemplateError, Templates};

/// One command: what the client sends, and the mock output to return.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommandSource {
    pub r#match: PatternSource,
    pub output: String,
    /// Send the output as it is, without treating it as a template.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub raw: bool,
    /// Modes the command works in. Without this, it works in every mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<Vec<String>>,
}

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error(transparent)]
    Match(#[from] MatchError),
    #[error(transparent)]
    Template(#[from] TemplateError),
    #[error("{place} captures `{name}`, which is already the name of a variable")]
    Capture { place: String, name: String },
    #[error("{place} refers to mode {mode:?}, which is not defined")]
    UnknownMode { place: String, mode: String },
}

#[derive(Debug)]
enum Output {
    Raw(String),
    Template {
        place: String,
        captures: Vec<String>,
    },
}

#[derive(Debug)]
pub struct CommandSet {
    matcher: Matcher<Output>,
    templates: Templates,
}

pub enum Resolved {
    Output(Result<String, TemplateError>),
    Ambiguous,
    Missing,
}

impl CommandSet {
    pub fn new(
        commands: &[CommandSource],
        is_mode: impl Fn(&str) -> bool,
    ) -> Result<Self, CommandError> {
        let mut matcher = Matcher::default();
        let mut templates = Templates::new()?;
        for (index, command) in commands.iter().enumerate() {
            // Numbered, since modes allow the same text more than once.
            let place = format!("command {} ({})", index + 1, command.r#match);
            for mode in command.modes.iter().flatten() {
                if !is_mode(mode) {
                    return Err(CommandError::UnknownMode {
                        place,
                        mode: mode.clone(),
                    });
                }
            }
            let output = if command.raw {
                Output::Raw(command.output.clone())
            } else {
                templates.add(&place, &command.output)?;
                Output::Template {
                    place,
                    captures: capture_names(&command.r#match),
                }
            };
            matcher.add(&command.r#match, command.modes.clone(), output)?;
        }
        Ok(Self { matcher, templates })
    }

    /// Tries out every template with the variables of a sample device.
    pub fn check(&self, sample: &Sample) -> Result<(), CommandError> {
        for output in self.matcher.values() {
            let Output::Template { place, captures } = output else {
                continue;
            };
            let mut sample = sample.clone();
            for name in captures {
                // A digit, so that `{{ port | int }}` passes.
                if sample.insert(name.clone(), "1".to_owned()).is_some() {
                    return Err(CommandError::Capture {
                        place: place.clone(),
                        name: name.clone(),
                    });
                }
            }
            self.templates.check(place, &sample)?;
        }
        Ok(())
    }

    pub fn resolve(
        &self,
        command: &str,
        mode: &str,
        accept: Accept,
        variables: &[Value],
    ) -> Resolved {
        match self.matcher.find(command, mode, accept) {
            Lookup::Missing => Resolved::Missing,
            Lookup::Ambiguous => Resolved::Ambiguous,
            Lookup::Found(Output::Raw(text), _) => Resolved::Output(Ok(text.clone())),
            Lookup::Found(Output::Template { place, .. }, captures) => {
                let captures = Value::from_pairs(captures);
                let variables = std::iter::once(captures).chain(variables.iter().cloned());
                Resolved::Output(self.templates.render(place, variables))
            }
        }
    }
}
