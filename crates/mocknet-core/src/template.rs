//! Output templates, and checking them before a client can trigger them.

use std::collections::BTreeMap;

use minijinja::syntax::SyntaxConfig;
use minijinja::value::merge_maps;
use minijinja::{Environment, UndefinedBehavior, Value};

/// Variables used to try out a template.
pub type Sample = BTreeMap<String, String>;

#[derive(Debug, thiserror::Error)]
#[error("template error in {place}: {message}")]
pub struct TemplateError {
    pub place: String,
    pub message: String,
}

fn error(place: &str, error: &minijinja::Error) -> TemplateError {
    TemplateError {
        place: place.to_owned(),
        message: error.to_string(),
    }
}

/// Templates lose their last newline when rendered.
pub fn end_with_newline(mut text: String) -> String {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Compiled templates, named after the place they come from.
#[derive(Debug)]
pub struct Templates(Environment<'static>);

impl Templates {
    pub fn new() -> Result<Self, TemplateError> {
        let mut environment = Environment::new();
        environment.set_undefined_behavior(UndefinedBehavior::Strict);
        // A line that holds only a `{% %}` tag leaves nothing in the output.
        let syntax = SyntaxConfig::builder()
            .trim_blocks(true)
            .lstrip_blocks(true)
            .build()
            .map_err(|e| error("the template settings", &e))?;
        environment.set_syntax(syntax);
        Ok(Self(environment))
    }

    pub fn add(&mut self, place: &str, source: &str) -> Result<(), TemplateError> {
        self.0
            .add_template_owned(place.to_owned(), source.to_owned())
            .map_err(|e| error(place, &e))
    }

    /// Renders with the given variable maps; earlier maps win.
    pub fn render(
        &self,
        place: &str,
        variables: impl IntoIterator<Item = Value>,
    ) -> Result<String, TemplateError> {
        // In `merge_maps` the last map wins, whatever its documentation says.
        let mut variables: Vec<Value> = variables.into_iter().collect();
        variables.reverse();
        self.0
            .get_template(place)
            .and_then(|template| template.render(merge_maps(variables)))
            .map_err(|e| error(place, &e))
    }

    /// Tries a template out. Unknown variables are reported even in a branch
    /// that the sample does not reach.
    pub fn check(&self, place: &str, sample: &Sample) -> Result<(), TemplateError> {
        let template = self.0.get_template(place).map_err(|e| error(place, &e))?;
        let mut unknown: Vec<String> = template
            .undeclared_variables(false)
            .into_iter()
            .filter(|name| !sample.contains_key(name))
            .filter(|name| self.0.globals().all(|(global, _)| global != name))
            .collect();
        unknown.sort();
        if let Some(name) = unknown.first() {
            return Err(TemplateError {
                place: place.to_owned(),
                message: format!("variable `{name}` is not defined"),
            });
        }
        template
            .render(sample)
            .map(drop)
            .map_err(|e| error(place, &e))
    }
}
