//! The command line of one login: resolving each line and keeping its state.

use std::sync::Arc;

use minijinja::Value;

use crate::commands::Resolved;
use crate::device::{Device, LiveDevice};
use crate::filter;
use crate::matcher::{Accept, Lookup, normalize};
use crate::profile::Action;
use crate::template::{TemplateError, end_with_newline};

/// Longer lines are cut, since a client can send any amount through `exec`.
const MAX_LINE: usize = 4096;
const MAX_USERNAME: usize = 64;

/// The level that a line was resolved from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// An empty line.
    Empty,
    /// A custom command of the device.
    Device,
    /// A command of this profile, which may be a parent of the device's own.
    Profile(Arc<str>),
    /// A mode change, paging control or logout.
    BuiltIn,
    Unknown,
}

/// What the client sees after sending a line.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Show this text, which is empty or ends in a newline, then a new prompt.
    Output {
        text: String,
        /// Pause after this many lines.
        page: Option<usize>,
    },
    /// End the session.
    Exit,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Reply {
    pub origin: Origin,
    pub step: Step,
}

/// The command-line state of one login.
#[derive(Debug)]
pub struct Session {
    device: Arc<LiveDevice>,
    username: String,
    mode: String,
    /// Rows of the client's screen, or `None` while output is not paged.
    rows: Option<u32>,
    has_terminal: bool,
}

impl Session {
    pub fn new(device: Arc<LiveDevice>, username: &str) -> Self {
        let mode = device.get().profile().initial_mode().to_owned();
        let printable = username.chars().filter(|c| !c.is_control());
        Self {
            device,
            username: printable.take(MAX_USERNAME).collect(),
            mode,
            rows: None,
            has_terminal: false,
        }
    }

    /// The device as it is now. An edit may have removed the session's mode, in
    /// which case it starts over in the initial one.
    fn current(&mut self) -> Arc<Device> {
        let device = self.device.get();
        if !device.profile().has_mode(&self.mode) {
            self.mode = device.profile().initial_mode().to_owned();
        }
        if device.profile().paging().is_none() {
            self.rows = None;
        }
        device
    }

    pub fn mode(&self) -> &str {
        &self.mode
    }

    /// Switches to a mode directly. Returns whether the profile has it.
    pub fn enter_mode(&mut self, mode: &str) -> bool {
        let known = self.device.get().profile().has_mode(mode);
        if known {
            mode.clone_into(&mut self.mode);
        }
        known
    }

    /// Turns paging on for a client with a terminal. Clients that do not know
    /// their height send 0 and get the profile's default.
    pub fn attach_terminal(&mut self, rows: u32) {
        self.has_terminal = true;
        self.rows = self.current().profile().paging().map(|paging| {
            if rows == 0 {
                paging.default_lines
            } else {
                rows
            }
        });
    }

    pub fn paging_prompt(&mut self) -> String {
        let device = self.current();
        let paging = device.profile().paging();
        paging.map_or_else(String::new, |paging| paging.prompt.clone())
    }

    pub fn prompt(&mut self) -> Result<String, TemplateError> {
        let device = self.current();
        let variables = self.variables(&device, None);
        device.profile().prompt(&self.mode, &variables)
    }

    /// Resolves one line: the device's commands, its profile, each parent
    /// profile, then built-ins, then the profile's unknown-command error.
    pub fn run(&mut self, line: &str) -> Result<Reply, TemplateError> {
        let device = self.current();
        let end = (0..=line.len().min(MAX_LINE)).rev();
        let end = end.into_iter().find(|at| line.is_char_boundary(*at));
        let line = &line[..end.unwrap_or(0)];
        let command = normalize(line);
        if command.is_empty() {
            return Ok(self.output(Origin::Empty, String::new()));
        }
        if let Some((base, pipe)) = line.split_once('|')
            && let Some(keywords) = device.profile().pipes()
        {
            // A command can be defined with its pipe, to mock odd output.
            if let Some(reply) = self.output_command(&device, &command, Accept::ExactOnly)?.0 {
                return Ok(reply);
            }
            let base = normalize(base);
            let Some(stages) = filter::parse(pipe, keywords).filter(|_| !base.is_empty()) else {
                return self.unknown(&device, &command);
            };
            let mut reply = self.dispatch(&device, &base)?;
            if let (Origin::Device | Origin::Profile(_), Step::Output { text, page }) =
                (&reply.origin, &mut reply.step)
            {
                for stage in &stages {
                    *text = stage.apply(text);
                    if matches!(stage, filter::Stage::NoMore) {
                        *page = None;
                    }
                }
            }
            return Ok(reply);
        }
        self.dispatch(&device, &command)
    }

    fn dispatch(&mut self, device: &Device, command: &str) -> Result<Reply, TemplateError> {
        let (reply, accept) = self.output_command(device, command, Accept::Any)?;
        if let Some(reply) = reply {
            return Ok(reply);
        }
        if let Some(reply) = self.built_in(device, command, accept)? {
            return Ok(reply);
        }
        self.unknown(device, command)
    }

    /// Looks for a command with mock output. Also returns what later levels may
    /// still match: once an abbreviation is ambiguous, no level may guess.
    fn output_command(
        &self,
        device: &Device,
        command: &str,
        mut accept: Accept,
    ) -> Result<(Option<Reply>, Accept), TemplateError> {
        let variables = self.variables(device, None);
        let own = device.commands().map(|set| (None, set));
        let layers = device.profile().layers().iter();
        let layers = layers.map(|layer| (Some(&layer.profile), layer.commands.as_ref()));
        for (profile, commands) in own.into_iter().chain(layers) {
            match commands.resolve(command, &self.mode, accept, &variables) {
                Resolved::Output(text) => {
                    let origin = profile.map_or(Origin::Device, |p| Origin::Profile(p.clone()));
                    return Ok((Some(self.output(origin, text?)), accept));
                }
                Resolved::Ambiguous => accept = Accept::ExactOrRegex,
                Resolved::Missing => {}
            }
        }
        Ok((None, accept))
    }

    fn built_in(
        &mut self,
        device: &Device,
        command: &str,
        accept: Accept,
    ) -> Result<Option<Reply>, TemplateError> {
        let profile = device.profile();
        let text = match profile.actions().find(command, &self.mode, accept) {
            Lookup::Found(Action::Logout, _) => {
                return Ok(Some(Reply {
                    origin: Origin::BuiltIn,
                    step: Step::Exit,
                }));
            }
            Lookup::Found(Action::DisablePaging, _) => {
                self.rows = None;
                profile.paging_off(&self.variables(device, None))?
            }
            Lookup::Found(Action::Enter { mode, output }, _) => {
                let text = match output {
                    Some(place) => profile.render(place, &self.variables(device, None))?,
                    None => String::new(),
                };
                self.mode.clone_from(mode);
                text
            }
            Lookup::Ambiguous | Lookup::Missing => {
                let length = command.rsplit_once(' ').and_then(|(command, rows)| {
                    let found = profile
                        .paging()?
                        .length_command
                        .find(command, &self.mode, accept);
                    matches!(found, Lookup::Found(..)).then_some(rows.parse::<u32>().ok()?)
                });
                let Some(rows) = length else {
                    return Ok(None);
                };
                self.rows = Some(rows).filter(|rows| *rows > 0 && self.has_terminal);
                if rows == 0 {
                    profile.paging_off(&self.variables(device, None))?
                } else {
                    String::new()
                }
            }
        };
        Ok(Some(self.output(Origin::BuiltIn, text)))
    }

    fn unknown(&self, device: &Device, command: &str) -> Result<Reply, TemplateError> {
        let variables = self.variables(device, Some(command));
        let text = device.profile().unknown_command(&self.mode, &variables)?;
        Ok(self.output(Origin::Unknown, text))
    }

    fn output(&self, origin: Origin, text: String) -> Reply {
        let text = end_with_newline(text);
        // The last row is for the paging prompt.
        let page = self.rows.map(|rows| rows.saturating_sub(1).max(1) as usize);
        Reply {
            origin,
            step: Step::Output { text, page },
        }
    }

    fn variables(&self, device: &Device, command: Option<&str>) -> [Value; 3] {
        let mut own = vec![("username", self.username.as_str())];
        own.extend(command.map(|command| ("command", command)));
        let [device, fixed] = device.variables();
        [Value::from_pairs(own), device, fixed]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::CommandSource;
    use crate::device::{Credentials, DeviceSpec};
    use crate::profile::{Profile, ProfileSource, compile_all};

    const BASE: &str = r#"
name: base
vendor: Test
os: TestOS
initial_mode: user
modes:
  user: { prompt: "{{ username }}@{{ hostname }}>" }
  admin: { prompt: "{{ hostname }}#" }
  config: { prompt: "{{ hostname }}(config)#", unknown_command: "" }
transitions:
  - { from: user, command: enable, to: admin }
  - { from: admin, command: configure terminal, to: config, output: "Configuring {{ hostname }}" }
  - { from: config, command: exit, to: admin }
  - { from: [admin, config], command: { regex: "leave( now)?" }, to: user }
paging:
  prompt: more
  default_lines: 24
  disable_commands: [terminal length 0]
  length_command: terminal length
pipes: { include: include, no-more: no-more }
unknown_command: "unknown: {{ command }}"
variables:
  color: red
  serial: { generate: "S####" }
commands:
  - { match: show version, output: "base version\nserial {{ serial }}\n" }
  - { match: show vlan, output: base vlan }
  - { match: show color, output: "{{ color }}" }
  - { match: show version | include odd, output: piped }
  - { match: { regex: "show port (?P<port>.+)" }, output: "port {{ port }}" }
  - { match: reload, output: reloading, modes: [admin] }
  - { match: show literal, raw: true, output: "{{ literal {%" }
"#;

    const CHILD: &str = r"
name: child
extends: base
variables: { color: blue }
commands:
  - { match: show version, output: child version }
  - { match: show clock, output: noon }
";

    fn session_with(id: u32, commands: &[(&str, &str)]) -> Session {
        session_with_variables(id, commands, &[])
    }

    fn session_with_variables(
        id: u32,
        commands: &[(&str, &str)],
        variables: &[(&str, &str)],
    ) -> Session {
        session_of(BASE, id, commands, variables)
    }

    /// A session on a device of `child`, whose parent is `base`.
    fn session_of(
        base: &str,
        id: u32,
        commands: &[(&str, &str)],
        variables: &[(&str, &str)],
    ) -> Session {
        let sources = [base, CHILD].map(|yaml| ProfileSource::from_yaml(yaml).unwrap());
        let profiles = compile_all(sources).unwrap();
        let spec = DeviceSpec {
            id,
            hostname: format!("dev-{id}"),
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
        let device = Device::new(1, spec, Arc::clone(&profiles["child"])).unwrap();
        Session::new(Arc::new(LiveDevice::new(Arc::new(device))), "ty\n")
    }

    fn session() -> Session {
        session_with(1, &[])
    }

    fn run(session: &mut Session, line: &str) -> (Origin, String) {
        let reply = session.run(line).unwrap();
        match reply.step {
            Step::Output { text, .. } => (reply.origin, text),
            Step::Exit => (reply.origin, "(exit)".into()),
        }
    }

    fn page(session: &mut Session, line: &str) -> Option<usize> {
        match session.run(line).unwrap().step {
            Step::Output { page, .. } => page,
            Step::Exit => panic!("{line:?} ended the session"),
        }
    }

    fn from(profile: &str) -> Origin {
        Origin::Profile(profile.into())
    }

    #[test]
    fn levels_resolve_in_order() {
        let mut s = session_with(1, &[("show vlan", "my vlan"), ("exit", "no way out")]);
        assert_eq!(
            run(&mut s, "show vlan"),
            (Origin::Device, "my vlan\n".into())
        );
        assert_eq!(run(&mut s, "show clock"), (from("child"), "noon\n".into()));
        assert_eq!(
            run(&mut s, "show version"),
            (from("child"), "child version\n".into())
        );
        assert_eq!(run(&mut s, "show color"), (from("base"), "blue\n".into()));
        assert_eq!(run(&mut s, "enable"), (Origin::BuiltIn, String::new()));
        assert_eq!(
            run(&mut s, "bogus  {{ x }}"),
            (Origin::Unknown, "unknown: bogus {{ x }}\n".into())
        );
        assert_eq!(run(&mut s, "  "), (Origin::Empty, String::new()));
        assert_eq!(
            run(&mut s, "exit"),
            (Origin::Device, "no way out\n".into()),
            "a custom command even beats a built-in"
        );
    }

    #[test]
    fn a_nearer_level_wins_even_with_a_weaker_match() {
        let mut s = session_with(1, &[("show versions", "mine")]);
        assert_eq!(run(&mut s, "show version").0, Origin::Device);
    }

    #[test]
    fn an_ambiguous_abbreviation_is_not_settled_by_a_later_level() {
        let mut s = session_with(1, &[("show users", "a"), ("show uptime", "b")]);
        assert_eq!(run(&mut s, "sh u").0, Origin::Unknown);
        let mut s = session_with(1, &[("show vlans", "a"), ("show vlan-map", "b")]);
        assert_eq!(run(&mut s, "sh vlan").0, Origin::Unknown);
        assert_eq!(
            run(&mut s, "show vlan").0,
            from("base"),
            "an exact match still counts"
        );
    }

    #[test]
    fn turning_paging_off_can_print_a_message() {
        let base = BASE.replace(
            "  length_command: terminal length\n",
            "  length_command: screen size\n  disable_output: No paging on {{ hostname }}\n",
        );
        let mut s = session_of(&base, 1, &[], &[]);
        s.attach_terminal(10);
        let message = (Origin::BuiltIn, "No paging on dev-1\n".to_owned());
        assert_eq!(
            run(&mut s, "screen size 5"),
            (Origin::BuiltIn, String::new())
        );
        assert_eq!(page(&mut s, "show clock"), Some(4));
        assert_eq!(run(&mut s, "screen size 0"), message);
        assert_eq!(page(&mut s, "show clock"), None);
        s.attach_terminal(10);
        assert_eq!(run(&mut s, "term len 0"), message);
        assert_eq!(page(&mut s, "show clock"), None);
    }

    #[test]
    fn custom_commands_belong_to_one_device() {
        run(&mut session_with(1, &[("show me", "x")]), "show me");
        assert_eq!(run(&mut session_with(2, &[]), "show me").0, Origin::Unknown);
    }

    #[test]
    fn generated_values_differ_by_device_but_repeat() {
        let text = |id| run(&mut session_with(id, &[("s", "{{ serial }}")]), "s").1;
        assert_eq!(text(1), text(1));
        assert_ne!(text(1), text(2));
    }

    #[test]
    fn device_variables_replace_fixed_and_generated_ones() {
        let variables = [("color", "green"), ("serial", "mine")];
        let mut s = session_with_variables(1, &[("s", "{{ serial }}")], &variables);
        assert_eq!(run(&mut s, "show color").1, "green\n");
        assert_eq!(run(&mut s, "s").1, "mine\n");
    }

    #[test]
    fn modes_change_the_prompt_and_the_commands() {
        let mut s = session();
        assert_eq!(
            s.prompt().unwrap(),
            "ty@dev-1>",
            "control characters dropped"
        );
        assert_eq!(run(&mut s, "reload").0, Origin::Unknown);
        run(&mut s, "en");
        assert_eq!(s.prompt().unwrap(), "dev-1#");
        assert_eq!(run(&mut s, "reload").0, from("base"));
        assert_eq!(run(&mut s, "conf t").1, "Configuring dev-1\n");
        assert_eq!(s.prompt().unwrap(), "dev-1(config)#");
        assert_eq!(run(&mut s, "anything"), (Origin::Unknown, String::new()));
        run(&mut s, "exit");
        assert_eq!(s.prompt().unwrap(), "dev-1#", "one level up");
        run(&mut s, "leave now");
        assert_eq!(s.prompt().unwrap(), "ty@dev-1>");
        assert_eq!(run(&mut s, "ex").1, "(exit)");
    }

    #[test]
    fn lines_that_only_hold_a_tag_leave_no_blank_line() {
        let output =
            "{% for i in range(2) %}\n  {% if i %}\n- {{ i }}\n  {% endif %}\n{% endfor %}\nend\n";
        let mut s = session_with(1, &[("list", output)]);
        assert_eq!(run(&mut s, "list").1, "- 1\nend\n");
    }

    #[test]
    fn regex_captures_and_raw_output() {
        let mut s = session();
        assert_eq!(run(&mut s, "show port {{ 1/1").1, "port {{ 1/1\n");
        assert_eq!(run(&mut s, "show literal").1, "{{ literal {%\n");
    }

    #[test]
    fn pipes_filter_output() {
        let mut s = session();
        assert_eq!(run(&mut s, "show clock | include noon").1, "noon\n");
        assert_eq!(run(&mut s, "show clock|i x").1, "");
        assert_eq!(
            run(&mut s, "show version | include odd"),
            (from("base"), "piped\n".into())
        );
        assert_eq!(run(&mut s, "show clock | count").0, Origin::Unknown);
        assert_eq!(run(&mut s, "| include x").0, Origin::Unknown);
        assert_eq!(
            run(&mut s, "bogus | include x"),
            (Origin::Unknown, "unknown: bogus\n".into()),
            "errors are not filtered"
        );
    }

    #[test]
    fn paging_needs_a_terminal_and_can_be_controlled() {
        let mut s = session();
        assert_eq!(page(&mut s, "show clock"), None);
        page(&mut s, "terminal length 10");
        assert_eq!(page(&mut s, "show clock"), None, "still no terminal");

        s.attach_terminal(0);
        assert_eq!(page(&mut s, "show clock"), Some(23), "profile default");
        s.attach_terminal(50);
        assert_eq!(page(&mut s, "show clock"), Some(49));
        assert_eq!(page(&mut s, "show clock | no-more"), None);
        assert_eq!(page(&mut s, "show clock"), Some(49), "only that once");
        page(&mut s, "term len 0");
        assert_eq!(page(&mut s, "show clock"), None);
        page(&mut s, "term len 10");
        assert_eq!(page(&mut s, "show clock"), Some(9));
        assert_eq!(run(&mut s, "terminal length x").0, Origin::Unknown);
    }

    #[test]
    fn edits_reach_an_open_session_at_its_next_command() {
        let mut s = session();
        s.attach_terminal(24);
        run(&mut s, "enable");
        run(&mut s, "configure terminal");

        let edited = session_with(1, &[("show clock", "midnight")]).device.get();
        s.device.set(edited);
        assert_eq!(s.prompt().unwrap(), "dev-1(config)#", "keeps its mode");
        assert_eq!(run(&mut s, "show clock").1, "midnight\n");

        let other = Profile::from_yaml(
            "{ name: x, vendor: X, os: X, initial_mode: only, modes: { only: { prompt: '>' } }, unknown_command: what }",
        );
        let spec = DeviceSpec {
            id: 1,
            hostname: "x".into(),
            credentials: Credentials::AcceptAny,
            variables: Default::default(),
            commands: Vec::new(),
        };
        let device = Device::new(1, spec, Arc::new(other.unwrap())).unwrap();
        s.device.set(Arc::new(device));
        assert_eq!(page(&mut s, "show clock"), None, "no longer paged");
        assert_eq!(s.prompt().unwrap(), ">", "its mode is gone");
    }

    #[test]
    fn a_mode_can_be_entered_directly() {
        let mut s = session();
        assert!(!s.enter_mode("missing"));
        assert!(s.enter_mode("config"));
        assert_eq!(s.mode(), "config");
        assert_eq!(s.prompt().unwrap(), "dev-1(config)#");
    }

    #[test]
    fn very_long_lines_are_cut() {
        let text = run(&mut session(), &"é".repeat(MAX_LINE)).1;
        assert!(text.len() < MAX_LINE + 20, "{}", text.len());
    }
}
