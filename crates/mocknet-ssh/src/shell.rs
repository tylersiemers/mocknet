//! Drives one SSH channel: an interactive shell or a single `exec` command.

use std::collections::VecDeque;

use mocknet_core::{Key, Pager, Session, Step};
use russh::server::Msg;
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tracing::{debug, error};

use crate::line_editor::{Event, LineEditor};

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

pub async fn serve(channel: Channel<Msg>, session: Session) {
    let (reader, writer) = channel.split();
    let mut shell = Shell {
        reader,
        writer,
        session,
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
    input: VecDeque<u8>,
    eof: bool,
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
                    if let Step::Output { text, .. } = self.execute(&command) {
                        self.write(with_crlf(&text).into_bytes()).await?;
                    }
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
                match self.execute(&line) {
                    Step::Output { text, page: None } => {
                        output.extend(with_crlf(&text).into_bytes());
                    }
                    Step::Output {
                        text,
                        page: Some(lines),
                    } => {
                        self.write(std::mem::take(&mut output)).await?;
                        self.page(Pager::new(text, lines), &mut editor).await?;
                    }
                    Step::Exit => {
                        self.write(output).await?;
                        return Ok(());
                    }
                }
                output.extend(self.prompt());
            }
            self.write(std::mem::take(&mut output)).await?;
        }
    }

    /// Shows output one page at a time, waiting for a key in between.
    async fn page(&mut self, mut pager: Pager, editor: &mut LineEditor) -> Result<(), Stop> {
        let prompt = self.session.paging_prompt().to_owned();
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

    fn execute(&mut self, line: &str) -> Step {
        self.session.run(line).map_or_else(
            |e| {
                error!(error = %e, "could not render output");
                Step::Output {
                    text: RENDER_FAILED.to_owned(),
                    page: None,
                }
            },
            |reply| reply.step,
        )
    }

    fn prompt(&self) -> Vec<u8> {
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
