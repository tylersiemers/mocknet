//! Drives one SSH channel: an interactive shell or a single `exec` command.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mocknet_core::{Key, Origin, Pager, Session, Step};
use russh::server::Msg;
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tracing::{debug, error};

use crate::line_editor::{Event, LineEditor};
use crate::observer::Command;
use crate::visit::{CommandFaults, Visit};

/// Input a client may send ahead of the output it has read. A client that goes
/// past this is not reading, so its channel is closed.
const MAX_TYPE_AHEAD: usize = 64 * 1024;

/// Time for output to leave before an injected fault drops the connection.
const DROP_DELAY: Duration = Duration::from_millis(100);

const RENDER_FAILED: &str = "% Internal error\n";

/// Why a channel is ending before the client finished with it.
#[derive(Debug)]
enum Stop {
    Closed,
    TypeAheadFull,
    /// The whole connection, as an injected fault.
    Dropped,
}

pub async fn serve(channel: Channel<Msg>, session: Session, visit: Arc<Visit>) {
    let (reader, writer) = channel.split();
    let mut shell = Shell {
        reader,
        writer,
        session,
        visit,
        input: VecDeque::new(),
        eof: false,
    };
    match shell.run().await {
        Err(Stop::TypeAheadFull) => debug!("client sent too much input without reading output"),
        Err(Stop::Dropped) => return,
        Ok(()) | Err(Stop::Closed) => {}
    }
    // The client may already be gone, in which case there is nobody to tell.
    let _ = shell.writer.eof().await;
    let _ = shell.writer.close().await;
}

struct Shell {
    reader: ChannelReadHalf,
    writer: ChannelWriteHalf<Msg>,
    session: Session,
    visit: Arc<Visit>,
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
    /// `None` for an empty line, which is not a command.
    faults: Option<CommandFaults>,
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
                    self.delay(&executed, &mut Vec::new()).await?;
                    if let Step::Output { text, .. } = &executed.step {
                        let text = with_crlf(text).into_bytes();
                        self.answer(&executed, Vec::new(), text, Vec::new()).await?;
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
                self.delay(&executed, &mut output).await?;
                match &mut executed.step {
                    Step::Output { text, page: None } => {
                        let text = with_crlf(text).into_bytes();
                        let prompt = self.prompt();
                        let before = std::mem::take(&mut output);
                        self.answer(&executed, before, text, prompt).await?;
                        self.report(&executed);
                    }
                    Step::Output {
                        text,
                        page: Some(lines),
                    } => {
                        let mut pager = Pager::new(std::mem::take(text), *lines);
                        let first = with_crlf(pager.next(Key::NextPage)).into_bytes();
                        // Reading the pages can take any amount of time.
                        self.report(&executed);
                        let before = std::mem::take(&mut output);
                        self.answer(&executed, before, first, Vec::new()).await?;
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

    /// Holds back the answer if a fault says so. What is in `output`, such as
    /// the echo of the command, is not held back.
    async fn delay(&mut self, executed: &Executed, output: &mut Vec<u8>) -> Result<(), Stop> {
        let delay = executed.faults.as_ref().map(CommandFaults::delay);
        match delay.filter(|delay| !delay.is_zero()) {
            Some(delay) => {
                self.write(std::mem::take(output)).await?;
                self.pause(delay).await
            }
            None => Ok(()),
        }
    }

    /// Sends the output of a command with what belongs before and after it, or
    /// drops the connection partway through.
    async fn answer(
        &mut self,
        executed: &Executed,
        mut output: Vec<u8>,
        text: Vec<u8>,
        after: Vec<u8>,
    ) -> Result<(), Stop> {
        let cut = executed.faults.as_ref();
        if let Some(cut) = cut.and_then(|faults| faults.cut(text.len())) {
            output.extend(text.iter().take(cut));
            self.send(output).await?;
            self.report(executed);
            self.pause(DROP_DELAY).await?;
            self.visit.drop_connection();
            return Err(Stop::Dropped);
        }
        output.extend(text);
        output.extend(after);
        self.send(output).await
    }

    /// Sends output at once or, if a fault says so, slowly.
    async fn send(&mut self, output: Vec<u8>) -> Result<(), Stop> {
        let Some(slow) = self.visit.endpoint.faults().chunks() else {
            return self.write(output).await;
        };
        let size = usize::try_from(slow.chunk_bytes).unwrap_or(usize::MAX);
        let interval = Duration::from_millis(slow.interval_ms.into());
        let mut chunks = output.chunks(size.max(1));
        if let Some(first) = chunks.next() {
            self.write(first.to_vec()).await?;
        }
        for chunk in chunks {
            self.pause(interval).await?;
            self.write(chunk.to_vec()).await?;
        }
        Ok(())
    }

    /// Shows the pages after the first, waiting for a key before each.
    async fn page(&mut self, mut pager: Pager, editor: &mut LineEditor) -> Result<(), Stop> {
        let prompt = self.session.paging_prompt();
        let width = prompt.chars().count();
        let erase = format!(
            "{back}{blank}{back}",
            back = "\x08".repeat(width),
            blank = " ".repeat(width)
        );
        let mut output = String::new();
        while !pager.is_done() {
            output.push_str(&prompt);
            self.send(output.into_bytes()).await?;
            let key = self.key(editor).await?;
            output = erase.clone();
            output.push_str(&with_crlf(pager.next(key)));
        }
        self.send(output.into_bytes()).await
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
        let is_command = origin != Some(Origin::Empty);
        Executed {
            faults: is_command.then(|| self.visit.next_command()),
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
            self.visit.observer.command(&Command {
                device: &self.visit.endpoint.device(),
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

    /// Waits, while input keeps being collected.
    async fn pause(&mut self, time: Duration) -> Result<(), Stop> {
        let sleep = tokio::time::sleep(time);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                () = &mut sleep => return Ok(()),
                message = self.reader.wait() => self.accept(message.ok_or(Stop::Closed)?)?,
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
