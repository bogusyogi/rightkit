use std::borrow::Cow;
use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use russh::client::{self, Handle, Msg};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, Preferred};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;

use crate::name::{keeper, tmux};
use crate::{Error, SessionName};

pub(crate) const STEP_TIMEOUT: Duration = Duration::from_secs(10);
const COMMAND_OUTPUT_LIMIT: usize = 64 * 1024;

/// A byte stream an SSH connection can run over.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Stream for T {}

/// The kind of host being logged in to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKind {
    /// macOS or Linux with tmux.
    Unix,
    /// Windows OpenSSH with the session keeper (`prana terminal`).
    Windows,
}

/// Who to log in as, with which key, and which host key is trusted.
#[derive(Clone)]
pub struct Login {
    pub user: String,
    pub key: Arc<PrivateKey>,
    /// The pinned host key. `None` is refused with [`Error::UnknownHostKey`].
    pub host_key: Option<PublicKey>,
    pub host: HostKind,
}

#[derive(Default)]
struct Verify {
    pinned: Option<PublicKey>,
    presented: Arc<Mutex<Option<PublicKey>>>,
}

impl client::Handler for Verify {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        *self
            .presented
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(key.clone());
        Ok(self
            .pinned
            .as_ref()
            .is_some_and(|pinned| pinned.key_data() == key.key_data()))
    }
}

fn config(pinned: Option<&PublicKey>) -> client::Config {
    let mut config = client::Config::default();
    // A silently dead path is noticed within about six seconds.
    config.keepalive_interval = Some(Duration::from_secs(2));
    config.keepalive_max = 2;
    config.channel_buffer_size = 32;
    if let Some(key) = pinned {
        // Ask for the pinned key's type, so a host with several keys presents that one.
        config.preferred = Preferred {
            key: Cow::Owned(vec![key.algorithm()]),
            ..Preferred::default()
        };
    }
    config
}

async fn handshake<S: Stream>(
    stream: S,
    pinned: Option<&PublicKey>,
) -> (Result<Handle<Verify>, russh::Error>, Option<PublicKey>) {
    let handler = Verify {
        pinned: pinned.cloned(),
        presented: Arc::default(),
    };
    let presented = handler.presented.clone();
    let connect = client::connect_stream(Arc::new(config(pinned)), stream, handler);
    let result = timeout(STEP_TIMEOUT, connect)
        .await
        .unwrap_or(Err(russh::Error::ConnectionTimeout));
    let key = presented
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    (result, key)
}

/// Reads the host key a host presents, without logging in. This is enrolment: show its
/// fingerprint to the owner and pin it only after they accept it.
pub async fn read_host_key<S: Stream>(stream: S) -> Result<PublicKey, Error> {
    match handshake(stream, None).await {
        (_, Some(key)) => Ok(key),
        (Err(error), None) => Err(Error::HostUnreachable(error.to_string())),
        (Ok(_), None) => Err(Error::Refused("the host presented no key".into())),
    }
}

/// One authenticated SSH connection.
pub(crate) struct Link(Handle<Verify>);

impl Link {
    pub(crate) async fn connect<D, F, S>(dial: &D, login: &Login) -> Result<Self, Error>
    where
        D: Fn() -> F,
        F: Future<Output = io::Result<S>>,
        S: Stream,
    {
        let stream = timeout(STEP_TIMEOUT, dial())
            .await
            .map_err(|_| Error::HostUnreachable("timed out".into()))?
            .map_err(|error| Error::HostUnreachable(error.to_string()))?;
        let (result, presented) = handshake(stream, login.host_key.as_ref()).await;
        let mut handle = match (result, presented) {
            (Ok(handle), _) => handle,
            (Err(_), Some(key)) => {
                let fingerprint = key.fingerprint(Default::default()).to_string();
                return Err(match &login.host_key {
                    None => Error::UnknownHostKey { fingerprint },
                    Some(pinned) if pinned.key_data() != key.key_data() => Error::HostKeyMismatch,
                    Some(_) => Error::HostUnreachable("the handshake failed".into()),
                });
            }
            // The host no longer offers a key of the pinned type.
            (
                Err(russh::Error::NoCommonAlgo {
                    kind: russh::AlgorithmKind::Key,
                    ..
                }),
                None,
            ) => {
                return Err(Error::HostKeyMismatch);
            }
            (Err(error), None) => return Err(Error::HostUnreachable(error.to_string())),
        };
        let key = PrivateKeyWithHashAlg::new(login.key.clone(), None);
        let auth = timeout(
            STEP_TIMEOUT,
            handle.authenticate_publickey(&login.user, key),
        )
        .await
        .map_err(|_| Error::HostUnreachable("timed out".into()))?
        .map_err(|error| Error::HostUnreachable(error.to_string()))?;
        if !auth.success() {
            return Err(Error::Refused("the host did not accept the key".into()));
        }
        Ok(Self(handle))
    }

    pub(crate) async fn channel(&self) -> Result<Channel<Msg>, Error> {
        timeout(STEP_TIMEOUT, self.0.channel_open_session())
            .await
            .map_err(|_| Error::HostUnreachable("timed out".into()))?
            .map_err(|error| Error::Refused(error.to_string()))
    }

    /// Runs a command without a terminal: exit status, stdout and stderr.
    async fn run(&self, command: String) -> Result<(u32, String, String), Error> {
        let mut channel = self.channel().await?;
        channel.exec(true, command).await.map_err(lost)?;
        let collect = async {
            let (mut status, mut out, mut err) = (None, Vec::new(), Vec::new());
            while let Some(message) = channel.wait().await {
                match message {
                    ChannelMsg::Data { data } if out.len() < COMMAND_OUTPUT_LIMIT => {
                        out.extend_from_slice(&data);
                    }
                    ChannelMsg::ExtendedData { data, .. } if err.len() < COMMAND_OUTPUT_LIMIT => {
                        err.extend_from_slice(&data);
                    }
                    ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                    ChannelMsg::Failure => {
                        return Err(Error::Refused("the host refused the command".into()));
                    }
                    _ => {}
                }
            }
            let status = status.ok_or_else(|| Error::HostUnreachable("connection lost".into()))?;
            let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
            Ok((status, text(out), text(err)))
        };
        timeout(STEP_TIMEOUT, collect)
            .await
            .map_err(|_| Error::HostUnreachable("timed out".into()))?
    }

    pub(crate) async fn has_session(
        &self,
        host: HostKind,
        name: &SessionName,
    ) -> Result<bool, Error> {
        if host == HostKind::Windows {
            return Ok(self.sessions(host).await?.contains(name));
        }
        let command = tmux(&format!("has-session -t '={name}'"));
        let status = self.run(command).await?.0;
        if status == 127 {
            return Err(no_tmux());
        }
        Ok(status == 0)
    }

    pub(crate) async fn sessions(&self, host: HostKind) -> Result<Vec<SessionName>, Error> {
        if host == HostKind::Windows {
            let (_, out, err) = self.run(keeper("list")).await?;
            let line = out.lines().next().unwrap_or_default();
            let Some(names) = line.strip_prefix("ok") else {
                let reason = line.strip_prefix("no ").unwrap_or(err.trim());
                return Err(Error::Refused(reason.to_owned()));
            };
            return Ok(names
                .split_whitespace()
                .filter_map(|name| SessionName::new(name).ok())
                .collect());
        }
        let command = tmux("list-sessions -F '#{session_name}'");
        let (status, out, err) = self.run(command).await?;
        if status == 127 {
            return Err(no_tmux());
        }
        // With no tmux server there are no sessions.
        if status != 0 && !err.contains("no server running") && !err.contains("error connecting") {
            return Err(Error::Refused(err.trim().to_owned()));
        }
        Ok(out
            .lines()
            .filter_map(|line| SessionName::new(line).ok())
            .collect())
    }
}

fn no_tmux() -> Error {
    Error::Refused("tmux is not installed on the host".into())
}

pub(crate) fn lost(error: russh::Error) -> Error {
    Error::HostUnreachable(error.to_string())
}
