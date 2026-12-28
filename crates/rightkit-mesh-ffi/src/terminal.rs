//! The phone's terminal: SSH (`rightkit-remote-terminal`) over the mesh's SSH tunnel to a paired
//! computer. The computer carries the tunnel to its own `127.0.0.1:22` only for a phone whose
//! `terminal` scope its owner switched on. The host key is pinned by the caller and the private key
//! is the caller's 32-byte Ed25519 seed; neither is stored here.

use std::io;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use rightkit_mesh::Mesh;
use rightkit_remote_terminal::{
    Error, Event, HostKind, Login, Open, PrivateKey, PublicKey, Session, SessionName, State,
    Terminal, list_sessions, open, read_host_key,
};
use russh::keys::ssh_key::private::Ed25519Keypair;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::pairing::{PmError, unhex, within};
use crate::{CONNECT_WAIT, Ctx, current, io_err, lock};

/// The first byte of the computer's answer on a tunnel stream (`rightkit-device-link-core` `tunnel`).
const TUNNEL_OK: u8 = 0;
const TUNNEL_NOT_ALLOWED: u8 = 1;
const TUNNEL_NO_LISTENER: u8 = 2;
const EVENTS: usize = 64;

/// Why the computer did not carry the last tunnel, when it said so.
type Refusal = Arc<Mutex<Option<PmError>>>;

struct Tunnel {
    _connection: Box<dyn Send>,
    recv: Box<dyn AsyncRead + Unpin + Send>,
    send: Box<dyn AsyncWrite + Unpin + Send>,
}

impl AsyncRead for Tunnel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.recv).poll_read(cx, buf)
    }
}

impl AsyncWrite for Tunnel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.send).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.send).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.send).poll_shutdown(cx)
    }
}

fn tunnel_refusal(status: u8) -> PmError {
    match status {
        TUNNEL_NOT_ALLOWED => PmError::new(
            "not_allowed",
            "that computer does not let this phone open a terminal",
        ),
        TUNNEL_NO_LISTENER => PmError::new("no_ssh_server", "nothing answers SSH on that computer"),
        _ => PmError::retry(
            "unreachable",
            "that computer could not reach its SSH server",
        ),
    }
}

async fn tunnel(
    mesh: Arc<Mesh>,
    key: [u8; 32],
    alpn: String,
    refusal: Refusal,
) -> io::Result<Tunnel> {
    *lock(&refusal) = None;
    let connection = mesh
        .connect(&key, alpn.as_bytes())
        .await
        .map_err(|e| io::Error::other(e.to_string()))?;
    let (mut send, mut recv) = connection.open_bi().await.map_err(io::Error::other)?;
    send.write_all(&[0u8]).await.map_err(io::Error::other)?;
    let mut status = [0u8; 1];
    AsyncReadExt::read_exact(&mut recv, &mut status)
        .await
        .map_err(io::Error::other)?;
    if status[0] != TUNNEL_OK {
        *lock(&refusal) = Some(tunnel_refusal(status[0]));
        return Err(io::Error::other("the tunnel was refused"));
    }
    Ok(Tunnel {
        _connection: Box::new(connection),
        recv: Box::new(recv),
        send: Box::new(send),
    })
}

fn term_error(error: Error) -> PmError {
    let text = error.to_string();
    match error {
        Error::UnknownHostKey { .. } => PmError::new("unknown_host_key", text),
        Error::HostKeyMismatch => PmError::new("host_key_changed", text),
        Error::HostUnreachable(_) => PmError::retry("unreachable", text),
        Error::Refused(_) => PmError::new("refused", text),
        Error::SessionGone(_) => PmError::new("session_gone", text),
        Error::SessionExists(_) => PmError::new("session_exists", text),
        Error::BadSessionName => PmError::new("bad_session_name", text),
        Error::NotConnected => PmError::retry("not_connected", text),
        Error::InputFull => PmError::retry("input_full", text),
    }
}

/// What the computer said about the tunnel explains a failure better than the SSH client can.
fn explain(refusal: &Refusal, error: Error) -> PmError {
    lock(refusal).take().unwrap_or_else(|| term_error(error))
}

fn private_key(seed: &[u8; 32]) -> Arc<PrivateKey> {
    Arc::new(PrivateKey::from(Ed25519Keypair::from_seed(seed)))
}

fn public_line(key: &PublicKey) -> Result<String, PmError> {
    key.to_openssh()
        .map_err(|e| PmError::new("internal", e.to_string()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Request {
    peer: String,
    alpn: String,
    #[serde(default)]
    user: String,
    #[serde(default)]
    host_key: String,
    /// `unix` or `windows`.
    #[serde(default)]
    host: String,
    /// `new`, `resume` or `shell` (Windows only).
    #[serde(default)]
    mode: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
}

pub(crate) fn parse(json: &str) -> Result<Request, PmError> {
    serde_json::from_str(json).map_err(|e| PmError::new("invalid_request", e.to_string()))
}

fn login(request: &Request, seed: &Zeroizing<[u8; 32]>) -> Result<Login, PmError> {
    if request.user.is_empty() {
        return Err(PmError::new("invalid_request", "the user name is empty"));
    }
    let host_key = if request.host_key.is_empty() {
        None
    } else {
        Some(
            PublicKey::from_openssh(&request.host_key)
                .map_err(|e| PmError::new("invalid_request", e.to_string()))?,
        )
    };
    Ok(Login {
        user: request.user.clone(),
        key: private_key(seed),
        host_key,
        host: if request.host == "windows" {
            HostKind::Windows
        } else {
            HostKind::Unix
        },
    })
}

fn what(request: &Request) -> Result<Open, PmError> {
    let name = || SessionName::new(&request.session).map_err(term_error);
    match request.mode.as_str() {
        "new" => Ok(Open::New(name()?)),
        "resume" => Ok(Open::Resume(name()?)),
        _ => Err(PmError::new(
            "invalid_request",
            "mode is new or resume",
        )),
    }
}

type Dialed = Pin<Box<dyn Future<Output = io::Result<Tunnel>> + Send>>;

/// The dialer for one computer: a fresh tunnel stream for each call, so a reattach gets its own.
fn dialer(
    request: &Request,
) -> Result<
    (
        Arc<Ctx>,
        Refusal,
        impl Fn() -> Dialed + Send + Sync + 'static,
    ),
    PmError,
> {
    let ctx = current()?;
    let host = ctx
        .trust
        .by_device(&request.peer)
        .ok_or_else(|| PmError::new("not_paired", "that computer is not paired with this phone"))?;
    let key = unhex::<32>(&host.endpoint_id)?;
    let refusal = Refusal::default();
    let (mesh, alpn, said) = (ctx.mesh.clone(), request.alpn.clone(), refusal.clone());
    let dial = move || -> Pin<Box<dyn Future<Output = io::Result<Tunnel>> + Send>> {
        Box::pin(tunnel(mesh.clone(), key, alpn.clone(), said.clone()))
    };
    Ok((ctx, refusal, dial))
}

pub(crate) fn public_key(seed: &Zeroizing<[u8; 32]>) -> Result<Value, PmError> {
    Ok(json!({ "publicKey": public_line(private_key(seed).public_key())? }))
}

pub(crate) fn host_key(request: &Request) -> Result<Value, PmError> {
    let (ctx, refusal, dial) = dialer(request)?;
    ctx.rt.block_on(async {
        let stream = within(CONNECT_WAIT, async { dial().await.map_err(io_err) })
            .await
            .map_err(|e| lock(&refusal).take().unwrap_or(e))?;
        let key = read_host_key(stream).await.map_err(term_error)?;
        Ok(json!({
            "hostKey": public_line(&key)?,
            "fingerprint": key.fingerprint(Default::default()).to_string(),
        }))
    })
}

pub(crate) fn sessions(request: &Request, seed: &Zeroizing<[u8; 32]>) -> Result<Value, PmError> {
    let login = login(request, seed)?;
    let (ctx, refusal, dial) = dialer(request)?;
    let names = ctx
        .rt
        .block_on(list_sessions(dial, &login))
        .map_err(|e| explain(&refusal, e))?;
    Ok(json!({ "sessions": names.iter().map(SessionName::as_str).collect::<Vec<_>>() }))
}

enum Command {
    Input(Vec<u8>, oneshot::Sender<Result<(), Error>>),
    Resize(u16, u16),
}

pub(crate) enum Next {
    Output(Vec<u8>),
    State(&'static str),
    Timeout,
    End,
}

/// One open terminal: a task owns the session, the calls talk to it over channels.
pub(crate) struct TermEntry {
    commands: mpsc::UnboundedSender<Command>,
    events: tokio::sync::Mutex<mpsc::Receiver<Event>>,
    task: tokio::task::JoinHandle<()>,
}

impl TermEntry {
    pub(crate) fn abort(&self) {
        self.task.abort();
    }
}

async fn drive(
    mut session: Session,
    mut commands: mpsc::UnboundedReceiver<Command>,
    out: mpsc::Sender<Event>,
) {
    // One event waits here while the reader is slow, so input and resize are still served.
    let mut pending = None;
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Input(bytes, answer)) => {
                    // A caller that stopped waiting needs no answer.
                    answer.send(session.input(&bytes)).unwrap_or_default();
                }
                Some(Command::Resize(cols, rows)) => session.resize(cols, rows),
                None => return,
            },
            event = session.next(), if pending.is_none() => match event {
                Some(event) => pending = Some(event),
                None => return,
            },
            permit = out.reserve(), if pending.is_some() => match (permit, pending.take()) {
                (Ok(permit), Some(event)) => permit.send(event),
                _ => return,
            },
        }
    }
}

pub(crate) fn start(request: &Request, seed: &Zeroizing<[u8; 32]>) -> Result<Value, PmError> {
    let login = login(request, seed)?;
    let what = what(request)?;
    let terminal = Terminal {
        term: "xterm-256color".to_owned(),
        cols: request.cols,
        rows: request.rows,
    };
    let (ctx, refusal, dial) = dialer(request)?;
    let session = ctx
        .rt
        .block_on(open(dial, login, what, terminal))
        .map_err(|e| explain(&refusal, e))?;
    let (commands, command_rx) = mpsc::unbounded_channel();
    let (event_tx, events) = mpsc::channel(EVENTS);
    let task = ctx.rt.spawn(drive(session, command_rx, event_tx));
    let id = ctx.next_stream.fetch_add(1, Ordering::Relaxed);
    lock(&ctx.terminals).insert(
        id,
        Arc::new(TermEntry {
            commands,
            events: tokio::sync::Mutex::new(events),
            task,
        }),
    );
    Ok(json!({ "terminalId": id }))
}

fn entry(id: u64) -> Result<(Arc<Ctx>, Arc<TermEntry>), PmError> {
    let ctx = current()?;
    let entry = lock(&ctx.terminals)
        .get(&id)
        .cloned()
        .ok_or_else(|| PmError::new("closed", "that terminal is closed"))?;
    Ok((ctx, entry))
}

fn state_word(state: State) -> &'static str {
    match state {
        State::Connected => "connected",
        State::Reattaching => "reattaching",
        State::SessionGone => "session_gone",
        State::HostUnreachable => "unreachable",
        State::KeyMismatch => "host_key_changed",
        State::Refused => "refused",
        State::Closed => "closed",
    }
}

pub(crate) fn next(id: u64, wait: Duration) -> Result<Next, PmError> {
    let Ok((ctx, entry)) = entry(id) else {
        return Ok(Next::End);
    };
    let next = ctx.rt.block_on(async {
        let mut events = entry.events.lock().await;
        match tokio::time::timeout(wait, events.recv()).await {
            Err(_) => Next::Timeout,
            Ok(None) => Next::End,
            Ok(Some(Event::Output(bytes))) => Next::Output(bytes),
            Ok(Some(Event::State(state))) => Next::State(state_word(state)),
        }
    });
    if matches!(next, Next::End) {
        close(id);
    }
    Ok(next)
}

pub(crate) fn input(id: u64, bytes: &[u8]) -> Result<Value, PmError> {
    let (ctx, entry) = entry(id)?;
    let gone = || PmError::new("closed", "that terminal is closed");
    let (answer, answered) = oneshot::channel();
    entry
        .commands
        .send(Command::Input(bytes.to_vec(), answer))
        .map_err(|_| gone())?;
    ctx.rt
        .block_on(answered)
        .map_err(|_| gone())?
        .map_err(term_error)?;
    Ok(json!({}))
}

pub(crate) fn resize(id: u64, cols: u16, rows: u16) -> Result<Value, PmError> {
    let (_, entry) = entry(id)?;
    entry
        .commands
        .send(Command::Resize(cols, rows))
        .map_err(|_| PmError::new("closed", "that terminal is closed"))?;
    Ok(json!({}))
}

/// Drop the connection. A tmux session stays on the computer.
pub(crate) fn close(id: u64) {
    if let Ok(ctx) = current()
        && let Some(entry) = lock(&ctx.terminals).remove(&id)
    {
        entry.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_is_the_same_phone_key_and_a_request_never_opens_a_shell_unasked() {
        let seed = Zeroizing::new([7; 32]);
        let line = public_key(&seed).expect("a key")["publicKey"].clone();
        assert!(line.as_str().is_some_and(|l| l.starts_with("ssh-ed25519 ")));
        assert_eq!(line, public_key(&seed).expect("a key")["publicKey"]);
        let request = parse(r#"{"peer":"p","alpn":"a"}"#).expect("a request");
        assert_eq!(what(&request).expect_err("no mode").code, "invalid_request");
        assert_eq!(tunnel_refusal(TUNNEL_NOT_ALLOWED).code, "not_allowed");
    }
}
