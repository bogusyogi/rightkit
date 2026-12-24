//! A worker thread that looks at each panel's surroundings and samples the host's readings, so
//! the window thread only reads the last answer.

use crate::panels::Bounds;
use rightkit_win_ui::raii::hwnd_from_key;
use std::mem::size_of;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

#[derive(Clone)]
pub struct Found {
    key: isize,
    bounds: Bounds,
    pub fullscreen: bool,
    pub cloaked: u32,
    pub cover: Option<String>,
}

pub struct Request {
    pub panels: Vec<(isize, Bounds)>,
    pub own: Vec<isize>,
}

impl Request {
    /// The survey of `panels`, with them and the host's other window `card` counted as its own.
    pub fn new(panels: Vec<(isize, Bounds)>, card: Option<isize>) -> Self {
        let mut own: Vec<isize> = panels.iter().map(|panel| panel.0).collect();
        own.extend(card);
        Self { panels, own }
    }
}

/// What the host supplies to the worker.
pub trait Host: Send + Sync + 'static {
    type Sample: Send + 'static;
    /// One reading of whatever the host shows, taken on the worker.
    fn sample(&self) -> Self::Sample;
    /// Whether a window covers the panel's monitor.
    fn fullscreen(&self, bounds: Bounds, own: &[isize]) -> bool;
    /// What covers a shown, uncloaked panel.
    fn cover(&self, key: isize, own: &[isize]) -> Option<String>;
    /// A survey is ready: wake the window thread.
    fn surveyed(&self);
}

struct Latest<S> {
    found: Vec<Found>,
    sample: Option<S>,
    busy: bool,
}

pub struct Survey<H: Host> {
    pub host: H,
    latest: Mutex<Latest<H::Sample>>,
    worker: Mutex<Option<Sender<Request>>>,
}

impl<H: Host> Survey<H> {
    pub const fn new(host: H) -> Self {
        Self {
            host,
            latest: Mutex::new(Latest {
                found: Vec::new(),
                sample: None,
                busy: false,
            }),
            worker: Mutex::new(None),
        }
    }

    fn latest(&self) -> MutexGuard<'_, Latest<H::Sample>> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn start(&'static self) -> std::io::Result<()> {
        let (sender, receiver) = channel::<Request>();
        std::thread::Builder::new()
            .name("panel-survey".into())
            .spawn(move || {
                for request in receiver {
                    let found = request
                        .panels
                        .iter()
                        .map(|(key, bounds)| self.look(*key, *bounds, &request.own))
                        .collect();
                    self.latest().found = found;
                    let sample = self.host.sample();
                    {
                        let mut latest = self.latest();
                        latest.sample = Some(sample);
                        latest.busy = false;
                    }
                    self.host.surveyed();
                }
            })?;
        *self.worker.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
        Ok(())
    }

    /// Hands the worker a survey. False when one is still running or no worker takes it.
    pub fn ask(&self, request: Request) -> bool {
        let mut latest = self.latest();
        if latest.busy {
            return false;
        }
        latest.busy = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|worker| worker.send(request).is_ok());
        latest.busy
    }

    pub fn take_sample(&self) -> Option<H::Sample> {
        self.latest().sample.take()
    }

    /// The last answer for this panel at these bounds, or one taken now.
    pub fn found(&self, key: isize, bounds: Bounds, own: &[isize]) -> Found {
        let known = self
            .latest()
            .found
            .iter()
            .find(|found| found.key == key && found.bounds == bounds)
            .cloned();
        known.unwrap_or_else(|| {
            let found = self.look(key, bounds, own);
            let mut latest = self.latest();
            latest.found.retain(|old| old.key != key);
            latest.found.push(found.clone());
            found
        })
    }

    fn look(&self, key: isize, bounds: Bounds, own: &[isize]) -> Found {
        let hwnd = hwnd_from_key(key);
        let fullscreen = self.host.fullscreen(bounds, own);
        let mut cloaked = 0u32;
        let mut cover = None;
        // SAFETY: a plain query on a window handle; a handle that has gone gives false.
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            // SAFETY: `cloaked` outlives the call and has the size the attribute needs.
            let known = unsafe {
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED,
                    &mut cloaked as *mut _ as *mut _,
                    size_of::<u32>() as u32,
                )
            }
            .is_ok();
            if !known || cloaked == 0 {
                cloaked = 0;
                cover = self.host.cover(key, own);
            }
        }
        Found {
            key,
            bounds,
            fullscreen,
            cloaked,
            cover,
        }
    }
}
