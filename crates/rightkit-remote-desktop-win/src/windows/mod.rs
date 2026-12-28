//! The session: one worker thread owning capture and encoder, and input injected from the caller's thread.

mod capture;
mod encoder;
mod inject;
mod system;

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ::windows::Win32::Media::MediaFoundation::{MFShutdown, MFStartup, MFSTARTUP_FULL, MF_VERSION};
use ::windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

use crate::input::Control;
use crate::{nv12, Config, EndReason, Error, Event, Input, Monitor};
use capture::Capture;
use encoder::Encoder;

fn failed(step: &'static str) -> impl Fn(::windows::core::Error) -> Error {
    move |e| Error::Failed(format!("{step} failed: {e}"))
}

/// The attached displays, in physical pixels.
pub fn monitors() -> Result<Vec<Monitor>, Error> {
    Ok(system::displays()?.into_iter().map(|(_, m)| m).collect())
}

struct State {
    control: Control,
    monitor: Monitor,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Releases whatever is held. What the system refuses stays owed for a later try.
fn release(state: &mut State) {
    if state.control.protected {
        return;
    }
    for input in state.control.releases() {
        if inject::send(state.monitor.rect, input).is_ok() {
            state.control.injected(input);
        }
    }
}

enum Command {
    Keyframe,
    Bitrate(u32),
    Stop,
}

/// A running remote desktop session. Dropping it stops it.
pub struct Session {
    state: Arc<Mutex<State>>,
    commands: Sender<Command>,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    /// Starts capturing the chosen monitor, view only.
    pub fn start(config: Config, sink: impl FnMut(Event) + Send + 'static) -> Result<Self, Error> {
        if !system::on_console() {
            return Err(Error::NotConsoleSession);
        }
        let monitor = monitors()?
            .into_iter()
            .find(|m| m.name == config.monitor)
            .ok_or(Error::NoSuchMonitor)?;
        let mut control = Control::default();
        control.generation = 1;
        control.protected = !system::on_user_desktop();
        let state = Arc::new(Mutex::new(State { control, monitor }));
        let (commands, inbox) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let shared = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("remote-desktop".into())
            .spawn(move || run(config, &shared, &inbox, &ready, sink))
            .map_err(|e| Error::Failed(e.to_string()))?;
        match started.recv() {
            Ok(Ok(())) => Ok(Self {
                state,
                commands,
                worker: Some(worker),
            }),
            Ok(Err(e)) => {
                let _ = worker.join();
                Err(e)
            }
            Err(_) => Err(Error::Failed("the session thread ended".into())),
        }
    }

    /// Allows or ends control; ending it releases everything held.
    pub fn set_control(&self, enabled: bool) {
        let mut state = lock(&self.state);
        state.control.enabled = enabled;
        if !enabled {
            release(&mut state);
        }
    }

    /// Injects one input aimed at the geometry `generation` of the latest [`Event::Geometry`].
    pub fn input(&self, generation: u32, input: Input) -> Result<(), Error> {
        let mut state = lock(&self.state);
        if !system::on_user_desktop() {
            return Err(Error::Refused(crate::Refusal::Protected));
        }
        state
            .control
            .admit(generation, &input)
            .map_err(Error::Refused)?;
        inject::send(state.monitor.rect, input)?;
        state.control.injected(input);
        Ok(())
    }

    pub fn request_keyframe(&self) {
        let _ = self.commands.send(Command::Keyframe);
    }

    pub fn set_bitrate(&self, bitrate_bps: u32) {
        let _ = self.commands.send(Command::Bitrate(bitrate_bps));
    }

    /// Releases held input and tears everything down.
    pub fn stop(self) {}
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        state.control.enabled = false;
        release(&mut state);
        drop(state);
        let _ = self.commands.send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// WinRT and Media Foundation for the life of the worker thread.
struct Runtime;

impl Runtime {
    fn start() -> Result<Self, Error> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(failed("RoInitialize"))?;
        if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
            unsafe { RoUninitialize() };
            return Err(failed("MFStartup")(e));
        }
        Ok(Self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            RoUninitialize();
        }
    }
}

struct Pipeline {
    encoder: Encoder,
    capture: Capture,
    picture: Vec<u8>,
}

impl Pipeline {
    fn start(name: &str, fps: u32, bitrate_bps: u32) -> Result<(Self, Monitor), Error> {
        let (handle, monitor) = system::displays()?
            .into_iter()
            .find(|(_, m)| m.name == name)
            .ok_or(Error::NoSuchMonitor)?;
        let capture = Capture::start(handle)?;
        let (width, height) = capture.picture();
        let encoder = Encoder::start(width, height, fps, bitrate_bps)?;
        let picture = vec![0; nv12::len(width as usize, height as usize)];
        Ok((
            Self {
                encoder,
                capture,
                picture,
            },
            monitor,
        ))
    }
}

fn run(
    mut config: Config,
    state: &Mutex<State>,
    inbox: &Receiver<Command>,
    ready: &Sender<Result<(), Error>>,
    mut sink: impl FnMut(Event),
) {
    config.fps = config.fps.clamp(1, 60);
    let _aware = system::Aware::enter();
    let started = Runtime::start().and_then(|runtime| {
        let pipeline = Pipeline::start(&config.monitor, config.fps, config.bitrate_bps)?;
        Ok((runtime, pipeline))
    });
    let (_runtime, pipeline) = match started {
        Ok((runtime, (pipeline, monitor))) => {
            lock(state).monitor = monitor;
            (runtime, pipeline)
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let reason = stream(config, pipeline, state, inbox, &mut sink)
        .unwrap_or_else(|e| EndReason::Failed(e.to_string()));
    let mut held = lock(state);
    held.control.enabled = false;
    release(&mut held);
    drop(held);
    sink(Event::Ended(reason));
}

fn stream(
    mut config: Config,
    pipeline: Pipeline,
    state: &Mutex<State>,
    inbox: &Receiver<Command>,
    sink: &mut impl FnMut(Event),
) -> Result<EndReason, Error> {
    let interval = Duration::from_secs(1) / config.fps;
    let clock = Instant::now();
    let mut pipeline = Some(pipeline);
    let mut next_frame = clock;
    let mut next_check = clock;
    let (mut have, mut fresh, mut keyframe) = (false, false, true);
    let (mut generation, mut protected, monitor) = {
        let state = lock(state);
        (
            state.control.generation,
            state.control.protected,
            state.monitor.clone(),
        )
    };
    sink(Event::Geometry {
        monitor,
        generation,
    });
    if protected {
        sink(Event::Protected(true));
    }
    loop {
        match inbox.recv_timeout(Duration::from_millis(3)) {
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => {
                return Ok(EndReason::Stopped)
            }
            Ok(Command::Keyframe) => keyframe = true,
            Ok(Command::Bitrate(bitrate)) => {
                config.bitrate_bps = bitrate;
                if let Some(p) = &pipeline {
                    p.encoder.set_bitrate(bitrate)?;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = Instant::now();
        if now >= next_check {
            next_check = now + Duration::from_millis(200);
            if !system::on_console() {
                return Ok(EndReason::ConsoleLost);
            }
            let now_protected = !system::on_user_desktop();
            if now_protected != protected {
                protected = now_protected;
                let mut held = lock(state);
                held.control.protected = protected;
                if !protected {
                    release(&mut held);
                    keyframe = true;
                    have = false;
                }
                drop(held);
                sink(Event::Protected(protected));
            }
            if !protected {
                let Some(monitor) = monitors()?.into_iter().find(|m| m.name == config.monitor)
                else {
                    return Ok(EndReason::DisplayGone);
                };
                let mut held = lock(state);
                if monitor != held.monitor {
                    generation += 1;
                    held.control.generation = generation;
                    release(&mut held);
                    held.monitor = monitor;
                    drop(held);
                    drop(pipeline.take());
                    let (rebuilt, monitor) =
                        Pipeline::start(&config.monitor, config.fps, config.bitrate_bps)?;
                    pipeline = Some(rebuilt);
                    (have, keyframe) = (false, true);
                    lock(state).monitor = monitor.clone();
                    sink(Event::Geometry {
                        monitor,
                        generation,
                    });
                }
            }
        }
        let Some(p) = pipeline.as_mut() else {
            continue;
        };
        for unit in p.encoder.drain()? {
            if !protected {
                sink(Event::AccessUnit {
                    data: unit.data,
                    keyframe: unit.keyframe,
                    timestamp_us: unit.timestamp_us,
                    generation,
                });
            }
        }
        if protected {
            p.capture.grab(&mut p.picture)?;
            continue;
        }
        if now < next_frame {
            continue;
        }
        if p.capture.grab(&mut p.picture)? {
            (have, fresh) = (true, true);
        }
        let time = clock.elapsed().as_micros() as u64;
        if have && (fresh || keyframe) && p.encoder.submit(&p.picture, time, keyframe)? {
            (fresh, keyframe) = (false, false);
            next_frame = now + interval;
        }
    }
}
