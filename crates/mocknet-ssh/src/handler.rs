//! Logins and channel requests for one SSH connection.

use std::borrow::Cow;
use std::net::SocketAddr;
use std::sync::Arc;

use mocknet_core::Session as CliSession;
use russh::server::{
    Auth, ChannelOpenHandle, Handler, Msg, PublicKeyOffer, Response, Session, VerifiedPublicKey,
};
use russh::{Channel, ChannelId, MethodKind, MethodSet, Pty};
use tokio::sync::oneshot;
use tracing::{debug, error, warn};

use crate::endpoint::Endpoint;
use crate::observer::{Login, Observer};
use crate::shell;

pub struct Connection {
    endpoint: Arc<Endpoint>,
    observer: Arc<dyn Observer>,
    client: SocketAddr,
    /// Set once logged in.
    username: Option<String>,
    /// Dropped after the key exchange, which tells the server to start another.
    key_exchange: Option<oneshot::Sender<()>>,
}

impl Connection {
    pub fn new(
        endpoint: Arc<Endpoint>,
        observer: Arc<dyn Observer>,
        client: SocketAddr,
        key_exchange: oneshot::Sender<()>,
    ) -> Self {
        Self {
            endpoint,
            observer,
            client,
            username: None,
            key_exchange: Some(key_exchange),
        }
    }

    /// Logs the attempt, but never the password.
    fn decide(&mut self, user: &str, method: &str, accepted: bool) -> Auth {
        let device = self.endpoint.device();
        let login = Login {
            device: &device,
            username: user,
            client: self.client,
        };
        let device = device.hostname();
        if accepted {
            // Thousands of these arrive at once, and logging is not free.
            debug!(device, user, method, "login accepted");
            if self.username.replace(user.to_owned()).is_none() {
                self.observer.logged_in(&login);
            }
            Auth::Accept
        } else {
            self.observer.login_failed(&login);
            warn!(device, user, method, "login rejected");
            reject()
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(username) = &self.username {
            self.observer.logged_out(&Login {
                device: &self.endpoint.device(),
                username,
                client: self.client,
            });
        }
    }
}

/// Rejects one attempt but keeps offering every method, as real devices do.
/// By default `russh` withdraws the method that failed, which stops clients
/// from retrying a password and makes Paramiko report the wrong error.
fn reject() -> Auth {
    Auth::Reject {
        proceed_with_methods: Some(login_methods()),
        partial_success: false,
    }
}

pub fn login_methods() -> MethodSet {
    let methods = [
        MethodKind::PublicKey,
        MethodKind::KeyboardInteractive,
        MethodKind::Password,
    ];
    MethodSet::from(&methods[..])
}

impl Handler for Connection {
    type Error = russh::Error;

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        // The first login attempt is the first sign that the key exchange is done.
        self.key_exchange = None;
        Ok(match self.endpoint.device().login_banner() {
            Some(Ok(text)) => Some(shell::with_crlf(&text)),
            Some(Err(e)) => {
                error!(error = %e, "could not render the login banner");
                None
            }
            None => None,
        })
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let accepted = self
            .endpoint
            .device()
            .credentials()
            .accepts_password(user, password);
        Ok(self.decide(user, "password", accepted))
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let Some(mut response) = response else {
            return Ok(Auth::Partial {
                name: Cow::Borrowed(""),
                instructions: Cow::Borrowed(""),
                prompts: Cow::Borrowed(&[(Cow::Borrowed("Password: "), false)]),
            });
        };
        let answer = response.next().unwrap_or_default();
        let password = String::from_utf8_lossy(&answer);
        let accepted = self
            .endpoint
            .device()
            .credentials()
            .accepts_password(user, &password);
        Ok(self.decide(user, "keyboard-interactive", accepted))
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        _offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(if self.endpoint.device().credentials().accepts_any_key() {
            Auth::Accept
        } else {
            reject()
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        _key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let accepted = self.endpoint.device().credentials().accepts_any_key();
        Ok(self.decide(user, "publickey", accepted))
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        let username = self.username.as_deref().unwrap_or_default();
        let session = CliSession::new(Arc::clone(self.endpoint.live()), username);
        let observer = Arc::clone(&self.observer);
        let endpoint = Arc::clone(&self.endpoint);
        tokio::spawn(shell::serve(channel, session, endpoint, observer));
        Ok(())
    }

    // The requests below are acted on by the channel's own task, which receives
    // them as messages. Here they are only acknowledged.

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        _name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }
}
