//! One SSH client session with an interactive shell.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use russh::client::{self, Handle, Msg};
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg};

/// Tall enough that no output is paged.
const ROWS: u32 = 10_000;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error(transparent)]
    Ssh(#[from] russh::Error),
    #[error("the login was rejected")]
    Rejected,
    #[error("the session ended")]
    Ended,
    #[error("no answer in time")]
    Timeout,
}

#[derive(Debug, Clone)]
pub struct Login {
    pub username: String,
    pub password: String,
    pub timeout: Duration,
}

pub struct Client {
    /// Dropping it would end the connection.
    _connection: Handle<KeyRecorder>,
    channel: Channel<Msg>,
    pub host_key: String,
    /// The last line of the prompt, which ends every answer.
    pub prompt: Vec<u8>,
    timeout: Duration,
}

/// Accepts every host key and remembers its fingerprint.
struct KeyRecorder(Arc<Mutex<String>>);

impl client::Handler for KeyRecorder {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if let PublicKeyOrCertificate::PublicKey { key, .. } = key {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) =
                key.fingerprint(HashAlg::Sha256).to_string();
        }
        Ok(true)
    }
}

impl Client {
    /// Logs in and waits for the first prompt.
    pub async fn connect(
        config: Arc<client::Config>,
        address: SocketAddr,
        login: &Login,
    ) -> Result<Self, ClientError> {
        tokio::time::timeout(login.timeout, Self::open(config, address, login))
            .await
            .map_err(|_| ClientError::Timeout)?
    }

    async fn open(
        config: Arc<client::Config>,
        address: SocketAddr,
        login: &Login,
    ) -> Result<Self, ClientError> {
        let host_key = Arc::new(Mutex::new(String::new()));
        let recorder = KeyRecorder(Arc::clone(&host_key));
        let mut connection = client::connect(config, address, recorder).await?;
        let result = connection
            .authenticate_password(&login.username, &login.password)
            .await?;
        if !result.success() {
            return Err(ClientError::Rejected);
        }
        let mut channel = connection.channel_open_session().await?;
        channel
            .request_pty(false, "vt100", 200, ROWS, 0, 0, &[])
            .await?;
        channel.request_shell(false).await?;

        // The server sends the greeting in one piece, ending in the prompt.
        let mut greeting = read(&mut channel).await?;
        while greeting.last().is_none_or(|byte| *byte == b'\n') {
            greeting.extend(read(&mut channel).await?);
        }
        let start = greeting
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |i| i + 1);
        let host_key = host_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Ok(Self {
            _connection: connection,
            channel,
            host_key,
            prompt: greeting.split_off(start),
            timeout: login.timeout,
        })
    }

    /// Runs a command and returns the size of the answer once the prompt is back.
    pub async fn run(&mut self, command: &str) -> Result<usize, ClientError> {
        let answer = async {
            self.channel
                .data_bytes(format!("{command}\r").into_bytes())
                .await?;
            let mut output = Vec::new();
            loop {
                output.extend(read(&mut self.channel).await?);
                if output.ends_with(&self.prompt) {
                    return Ok(output.len());
                }
            }
        };
        tokio::time::timeout(self.timeout, answer)
            .await
            .map_err(|_| ClientError::Timeout)?
    }
}

async fn read(channel: &mut Channel<Msg>) -> Result<Vec<u8>, ClientError> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data }) => return Ok(data.to_vec()),
            Some(ChannelMsg::Eof | ChannelMsg::Close) | None => return Err(ClientError::Ended),
            Some(_) => {}
        }
    }
}
