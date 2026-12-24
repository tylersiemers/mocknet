//! Drives one SSH channel: an interactive shell or a single `exec` command.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use mocknet_core::{Key, Origin, Pager, Session, Step};
use russh::server::Msg;
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tracing::{debug, error};

use crate::endpoint::Endpoint;
use crate::line_editor::{Event, LineEditor};
use crate::observer::{Command, Observer};

/// Input a client may send ahead of the output it has read. A client that goes
/// past this is not reading, so its channel is closed.
const MAX_TYPE_AHEAD: usize = 64 * 1024;

const RENDER_FAILED: &str = "% Internal error\n";

/// Why a channel is ending before the client finished with it.
#[derive(Debug)]
enum Stop {
    Closed,
    TypeAheadFull,
}

pub async fn serve(
    channel: Channel<Msg>,
    session: Session,
    endpoint: Arc<Endpoint>,
    observer: Arc<dyn Observer>,
) {
    let (reader, writer) = channel.split();
    let mut shell = Shell {
        reader,
        writer,
        session,
        endpoint,
        observer,
        input: VecDeque::new(),
        eof: false,
    };
    if let Err(Stop::TypeAheadFull) = shell.run().await {
        debug!("client sent too much input without reading output");
    }
    // The client may already be gone, in which case there is nobody to tell.
    let _ = shell.writer.eof().await;
    let _ = shell.writer.close().await;
}

struct Shell {
    reader: ChannelReadHalf,
    writer: ChannelWriteHalf<Msg>,
    session: Session,
    endpoint: Arc<Endpoint>,
    observer: Arc<dyn Observer>,
    input: VecDeque<u8>,
    eof: bool,
}

/// A command that was run and what to show for it.
struct Executed {
    line: String,
    /// `None` if its output could not be rendered.
    origin: Option<Origin>,
    unmatched: bool,
    step: Step,
    started: Instant,
}

impl Shell {
    async fn run(&mut self) -> Result<(), Stop> {
        let mut has_pty = false;
        loop {
            match self.reader.wait().await.ok_or(Stop::Closed)? {
                ChannelMsg::RequestPty { row_height, .. } => {
                    has_pty = true;
                    self.session.attach_terminal(row_height);
                }
                ChannelMsg::RequestShell { .. } => {
                    self.interact(has_pty).await?;
                    break;
                }
                ChannelMsg::Exec { command, .. } => {
                    let command = String::from_utf8_lossy(&command).into_owned();
                    // Nobody is there to press a key, so without paging.
                    let executed = self.execute(command);
                    if let Step::Output { text, .. } = &executed.step {
                        self.write(with_crlf(text).into_bytes()).await?;
                    }
                    self.report(&executed);
                    break;
                }
                ChannelMsg::Eof | ChannelMsg::Close => return Err(Stop::Closed),
                other => self.accept(other)?,
            }
        }
        let _ = self.writer.exit_status(0).await;
        Ok(())
    }

    async fn interact(&mut self, echo_input: bool) -> Result<(), Stop> {
        let mut editor = LineEditor::default();
        let mut output = self.prompt();
        loop {
            // Write after each command rather than after each packet: one packet
            // can hold thousands of commands, and their output must not pile up.
            let mut echo = Vec::new();
            let event = loop {
                match self.input.pop_front() {
                    Some(byte) => {
                        if let Some(event) = editor.feed(byte, &mut echo) {
                            break Some(event);
                        }
                    }
                    None => break None,
                }
            };
            if echo_input {
                output.append(&mut echo);
            }
            let line = match event {
                Some(Event::Line(line)) => Some(line),
                Some(Event::Interrupt) => {
                    output.extend(self.prompt());
                    None
                }
                None if self.eof => match editor.take_partial() {
                    Some(line) => Some(line),
                    None => {
                        self.write(output).await?;
                        return Ok(());
                    }
                },
                None => {
                    self.write(std::mem::take(&mut output)).await?;
                    if self.eof || !self.input.is_empty() {
                        // Arrived during the write; no further message may come.
                        continue;
                    }
                    let message = self.reader.wait().await.ok_or(Stop::Closed)?;
                    self.accept(message)?;
                    continue;
                }
            };
            if let Some(line) = line {
                let mut executed = self.execute(line);
                match &mut executed.step {
                    Step::Output { text, page: None } => {
                        output.extend(with_crlf(text).into_bytes());
                        output.extend(self.prompt());
                        self.write(std::mem::take(&mut output)).await?;
                        self.report(&executed);
                    }
                    Step::Output {
                        text,
                        page: Some(lines),
                    } => {
                        let pager = Pager::new(std::mem::take(text), *lines);
                        // Reading the pages can take any amount of time.
                        self.report(&executed);
                        self.write(std::mem::take(&mut output)).await?;
                        self.page(pager, &mut editor).await?;
                        output.extend(self.prompt());
                    }
                    Step::Exit => {
                        self.report(&executed);
                        self.write(output).await?;
                        return Ok(());
                    }
                }
            }
            self.write(std::mem::take(&mut output)).await?;
        }
    }

    /// Shows output one page at a time, waiting for a key in between.
    async fn page(&mut self, mut pager: Pager, editor: &mut LineEditor) -> Result<(), Stop> {
        let prompt = self.session.paging_prompt();
        let width = prompt.chars().count();
        let erase = format!(
            "{back}{blank}{back}",
            back = "\x08".repeat(width),
            blank = " ".repeat(width)
        );
        let mut output = with_crlf(pager.next(Key::NextPage));
        while !pager.is_done() {
            output.push_str(&prompt);
            self.write(output.into_bytes()).await?;
            let key = self.key(editor).await?;
            output = erase.clone();
            output.push_str(&with_crlf(pager.next(key)));
        }
        self.write(output.into_bytes()).await
    }

    async fn key(&mut self, editor: &mut LineEditor) -> Result<Key, Stop> {
        loop {
            while let Some(byte) = self.input.pop_front() {
                if let Some(key) = editor.feed_key(byte) {
                    return Ok(key);
                }
            }
            if self.eof {
                return Ok(Key::Quit);
            }
            let message = self.reader.wait().await.ok_or(Stop::Closed)?;
            self.accept(message)?;
        }
    }

    fn execute(&mut self, line: String) -> Executed {
        let started = Instant::now();
        let (origin, step) = match self.session.run(&line) {
            Ok(reply) => (Some(reply.origin), reply.step),
            Err(e) => {
                error!(error = %e, "could not render output");
                let text = RENDER_FAILED.to_owned();
                (None, Step::Output { text, page: None })
            }
        };
        let shows_text = matches!(&step, Step::Output { text, .. } if !text.is_empty());
        Executed {
            line,
            unmatched: origin == Some(Origin::Unknown) && shows_text,
            origin,
            step,
            started,
        }
    }

    fn report(&self, executed: &Executed) {
        // An empty line is not a command.
        let origin = executed.origin.as_ref().filter(|o| **o != Origin::Empty);
        if let Some(origin) = origin {
            self.observer.command(&Command {
                device: &self.endpoint.device(),
                line: &executed.line,
                origin,
                unmatched: executed.unmatched,
                elapsed: executed.started.elapsed(),
            });
        }
    }

    fn prompt(&mut self) -> Vec<u8> {
        match self.session.prompt() {
            Ok(prompt) => with_crlf(&prompt).into_bytes(),
            Err(e) => {
                error!(error = %e, "could not render prompt");
                b"#".to_vec()
            }
        }
    }

    /// Sends output, waiting while the client is slow to read it.
    ///
    /// Input keeps being collected meanwhile. If it were not, the connection
    /// would stall: it could not get past our unread input to the message that
    /// lets us send more.
    async fn write(&mut self, output: Vec<u8>) -> Result<(), Stop> {
        if output.is_empty() {
            return Ok(());
        }
        let Self {
            reader,
            writer,
            input,
            eof,
            ..
        } = self;
        let sending = writer.data_bytes(output);
        tokio::pin!(sending);
        loop {
            tokio::select! {
                result = &mut sending => return result.map_err(|_| Stop::Closed),
                message = reader.wait() => collect(message.ok_or(Stop::Closed)?, input, eof)?,
            }
        }
    }

    fn accept(&mut self, message: ChannelMsg) -> Result<(), Stop> {
        collect(message, &mut self.input, &mut self.eof)
    }
}

fn collect(message: ChannelMsg, input: &mut VecDeque<u8>, eof: &mut bool) -> Result<(), Stop> {
    match message {
        ChannelMsg::Data { data } => {
            if input.len() + data.len() > MAX_TYPE_AHEAD {
                return Err(Stop::TypeAheadFull);
            }
            input.extend(data.iter());
        }
        ChannelMsg::Eof => *eof = true,
        ChannelMsg::Close => return Err(Stop::Closed),
        // Window changes, signals and environment variables have no effect.
        _ => {}
    }
    Ok(())
}

pub fn with_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}
