use std::future::Future;
use std::io;
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::link::{Link, STEP_TIMEOUT, lost};
use crate::name::{input_frames, keeper, resize_frame, tmux};
use crate::{Error, HostKind, Login, SessionName, Stream};

/// Output chunks held for a slow reader before the host is made to wait.
const OUTPUT_CHUNKS: usize = 64;
const INPUT_CHUNKS: usize = 64;
/// Largest single [`Session::input`].
pub const MAX_INPUT: usize = 64 * 1024;
const REATTACH_ATTEMPTS: u32 = 30;
const REPLY_LIMIT: usize = 1024;

/// What to open. Nothing is ever opened that was not asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    /// A new session; fails if the name is taken.
    New(SessionName),
    /// An existing session; fails if it is missing.
    Resume(SessionName),
}

/// The terminal: `TERM` and size in cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    pub term: String,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Connected,
    /// The stream dropped; the same session is being attached again.
    Reattaching,
    /// The session no longer exists.
    SessionGone,
    /// One reattach attempt could not reach the host. Another follows unless the events end.
    HostUnreachable,
    KeyMismatch,
    Refused,
    /// The terminal program ended or detached and its session, if any, remains.
    Closed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    State(State),
    /// Raw terminal bytes, stdout and stderr together.
    Output(Vec<u8>),
}

/// An open terminal. Dropping it cancels everything; the session stays on the host.
pub struct Session {
    input: mpsc::Sender<Vec<u8>>,
    size: watch::Sender<(u16, u16)>,
    state: watch::Receiver<State>,
    events: mpsc::Receiver<Event>,
    task: JoinHandle<()>,
}

impl Session {
    /// Sends keystrokes. Rejected while not connected, so nothing is replayed after a reattach.
    pub fn input(&self, bytes: &[u8]) -> Result<(), Error> {
        if *self.state.borrow() != State::Connected {
            return Err(Error::NotConnected);
        }
        if bytes.len() > MAX_INPUT {
            return Err(Error::InputFull);
        }
        self.input
            .try_send(bytes.to_vec())
            .map_err(|_| Error::InputFull)
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.size.send_replace(clamp(cols, rows));
    }

    /// The next event, or `None` once the terminal is over.
    pub async fn next(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    pub fn cancel(self) {}
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn clamp(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(1, 1000), rows.clamp(1, 1000))
}

/// The sessions on a host.
pub async fn list_sessions<D, F, S>(dial: D, login: &Login) -> Result<Vec<SessionName>, Error>
where
    D: Fn() -> F,
    F: Future<Output = io::Result<S>>,
    S: Stream,
{
    let link = Link::connect(&dial, login).await?;
    link.sessions(login.host).await
}

/// Opens a terminal. `dial` makes a fresh stream to the host's SSH server and is called again for
/// each reattach. Must run inside a tokio runtime.
pub async fn open<D, F, S>(
    dial: D,
    login: Login,
    what: Open,
    terminal: Terminal,
) -> Result<Session, Error>
where
    D: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = io::Result<S>> + Send + 'static,
    S: Stream,
{
    let size = clamp(terminal.cols, terminal.rows);
    let link = Link::connect(&dial, &login).await?;
    let attached = attach(&link, login.host, &what, &terminal.term, size).await?;

    let (input, input_rx) = mpsc::channel(INPUT_CHUNKS);
    let (size, size_rx) = watch::channel(size);
    let (state_tx, state) = watch::channel(State::Connected);
    let (events_tx, events) = mpsc::channel(OUTPUT_CHUNKS);
    let driver = Driver {
        dial,
        login,
        term: terminal.term,
        input: input_rx,
        size: size_rx,
        state: state_tx,
        events: events_tx,
    };
    let task = tokio::spawn(driver.run(link, attached, what));
    Ok(Session {
        input,
        size,
        state,
        events,
        task,
    })
}

/// An attached channel and any output that arrived with the keeper's reply.
type Attached = (Channel<Msg>, Vec<u8>);

async fn attach(
    link: &Link,
    host: HostKind,
    what: &Open,
    term: &str,
    (cols, rows): (u16, u16),
) -> Result<Attached, Error> {
    let (verb, name) = match what {
        Open::New(name) => ("new", name),
        Open::Resume(name) => ("resume", name),
    };
    let command = match host {
        // The keeper itself keeps `new` and `resume` apart.
        HostKind::Windows => keeper(&format!("{verb} {name} {cols} {rows}")),
        HostKind::Unix => {
            let exists = link.has_session(host, name).await?;
            match what {
                Open::New(_) if exists => return Err(Error::SessionExists(name.clone())),
                Open::New(_) => tmux(&format!("new-session -s '{name}'")),
                Open::Resume(_) if !exists => return Err(Error::SessionGone(name.clone())),
                Open::Resume(_) => tmux(&format!("attach-session -t '={name}'")),
            }
        }
    };
    let mut channel = link.channel().await?;
    if host == HostKind::Unix {
        channel
            .request_pty(true, term, cols.into(), rows.into(), 0, 0, &[])
            .await
            .map_err(lost)?;
        accepted(&mut channel).await?;
    }
    channel.exec(true, command).await.map_err(lost)?;
    accepted(&mut channel).await?;
    let first = if host == HostKind::Windows {
        keeper_reply(&mut channel, name).await?
    } else {
        Vec::new()
    };
    Ok((channel, first))
}

/// Reads the keeper's `ok` or `no <reason>` line and returns what followed it.
async fn keeper_reply(channel: &mut Channel<Msg>, name: &SessionName) -> Result<Vec<u8>, Error> {
    let reply = async {
        let (mut seen, mut errors, mut exited) = (Vec::new(), Vec::new(), false);
        loop {
            if let Some(end) = seen.iter().position(|byte| *byte == b'\n') {
                let rest = seen.split_off(end + 1);
                let line = String::from_utf8_lossy(&seen);
                let line = line.trim();
                return match line.strip_prefix("no ") {
                    None if line == "ok" => Ok(rest),
                    Some("no such session") => Err(Error::SessionGone(name.clone())),
                    Some("a session with that name already exists") => {
                        Err(Error::SessionExists(name.clone()))
                    }
                    reason => Err(Error::Refused(reason.unwrap_or(line).to_owned())),
                };
            }
            if seen.len() > REPLY_LIMIT {
                return Err(Error::Refused("the host's reply is not a keeper's".into()));
            }
            match channel.wait().await {
                Some(ChannelMsg::Data { data }) => seen.extend_from_slice(&data),
                Some(ChannelMsg::ExtendedData { data, .. }) if errors.len() < REPLY_LIMIT => {
                    errors.extend_from_slice(&data);
                }
                Some(ChannelMsg::ExitStatus { .. }) => exited = true,
                Some(ChannelMsg::Close) | None if exited => {
                    let text = String::from_utf8_lossy(&errors).trim().to_owned();
                    return Err(Error::Refused(text));
                }
                Some(_) => {}
                None => return Err(Error::HostUnreachable("connection lost".into())),
            }
        }
    };
    timeout(STEP_TIMEOUT, reply)
        .await
        .map_err(|_| Error::HostUnreachable("timed out".into()))?
}

async fn accepted(channel: &mut Channel<Msg>) -> Result<(), Error> {
    let reply = async {
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(()),
                Some(ChannelMsg::Failure) => {
                    return Err(Error::Refused("the host refused the terminal".into()));
                }
                Some(_) => {}
                None => return Err(Error::HostUnreachable("connection lost".into())),
            }
        }
    };
    timeout(STEP_TIMEOUT, reply)
        .await
        .map_err(|_| Error::HostUnreachable("timed out".into()))?
}

struct Driver<D> {
    dial: D,
    login: Login,
    term: String,
    input: mpsc::Receiver<Vec<u8>>,
    size: watch::Receiver<(u16, u16)>,
    state: watch::Sender<State>,
    events: mpsc::Sender<Event>,
}

impl<D, F, S> Driver<D>
where
    D: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = io::Result<S>> + Send + 'static,
    S: Stream,
{
    async fn run(mut self, mut link: Link, mut attached: Attached, what: Open) {
        self.report(State::Connected).await;
        let (Open::New(name) | Open::Resume(name)) = what;
        loop {
            let (channel, first) = attached;
            if !first.is_empty() && self.events.send(Event::Output(first)).await.is_err() {
                return;
            }
            let exited = self.pump(channel).await;
            // The program ended on a live connection: detached, or the session is over.
            if exited && let Ok(exists) = link.has_session(self.login.host, &name).await {
                let end = if exists {
                    State::Closed
                } else {
                    State::SessionGone
                };
                return self.report(end).await;
            }
            self.report(State::Reattaching).await;
            match self.reattach(&name).await {
                Ok(new) => (link, attached) = new,
                Err(end) => return self.report(end).await,
            }
            // Anything queued for the old connection is discarded, never replayed.
            while self.input.try_recv().is_ok() {}
            self.report(State::Connected).await;
        }
    }

    async fn report(&self, state: State) {
        self.state.send_replace(state);
        // A dropped session needs no more events.
        let _ = self.events.send(Event::State(state)).await;
    }

    /// Copies both ways until the channel ends. True when the remote program exited by itself.
    async fn pump(&mut self, channel: Channel<Msg>) -> bool {
        let (mut read, write) = channel.split();
        let events = &self.events;
        let framed = self.login.host == HostKind::Windows;
        let output = async {
            let mut exited = false;
            while let Some(message) = read.wait().await {
                match message {
                    ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                        if events.send(Event::Output(data.to_vec())).await.is_err() {
                            break;
                        }
                    }
                    ChannelMsg::ExitStatus { .. } | ChannelMsg::ExitSignal { .. } => exited = true,
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            exited
        };
        let (input, size) = (&mut self.input, &mut self.size);
        let keys = async {
            // The size may have changed while there was no connection.
            size.mark_changed();
            loop {
                let sent = tokio::select! {
                    Some(bytes) = input.recv() => {
                        let bytes = if framed { input_frames(&bytes) } else { bytes };
                        write.data_bytes(bytes).await
                    }
                    Ok(()) = size.changed() => {
                        let (cols, rows) = *size.borrow_and_update();
                        if framed {
                            write.data_bytes(resize_frame(cols, rows).to_vec()).await
                        } else {
                            write.window_change(cols.into(), rows.into(), 0, 0).await
                        }
                    }
                    else => break,
                };
                if sent.is_err() {
                    break;
                }
            }
            // The reader decides how the channel ended.
            std::future::pending::<()>().await
        };
        tokio::select! {
            exited = output => exited,
            () = keys => false,
        }
    }

    async fn reattach(&self, name: &SessionName) -> Result<(Link, Attached), State> {
        let what = Open::Resume(name.clone());
        let mut delay = Duration::from_millis(200);
        for _ in 0..REATTACH_ATTEMPTS {
            sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(2));
            let attempt = async {
                let link = Link::connect(&self.dial, &self.login).await?;
                let size = *self.size.borrow();
                let host = self.login.host;
                let attached = attach(&link, host, &what, &self.term, size).await?;
                Ok((link, attached))
            };
            match attempt.await {
                Ok(attached) => return Ok(attached),
                Err(Error::HostUnreachable(_)) => {
                    self.report(State::HostUnreachable).await;
                    self.report(State::Reattaching).await;
                }
                Err(Error::SessionGone(_)) => return Err(State::SessionGone),
                Err(Error::HostKeyMismatch) => return Err(State::KeyMismatch),
                Err(_) => return Err(State::Refused),
            }
        }
        Err(State::HostUnreachable)
    }
}
