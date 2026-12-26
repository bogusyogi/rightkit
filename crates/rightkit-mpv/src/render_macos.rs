//! macOS: draws mpv's frames into the view from [`crate::surface`] through libmpv's OpenGL render API.
//! One thread owns the render context and is the only one that draws.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use super::Core;
use crate::surface::{target, Target};
use crate::{lock, MpvError};

const PARAM_API_TYPE: c_int = 1;
const PARAM_OPENGL_INIT: c_int = 2;
const PARAM_OPENGL_FBO: c_int = 3;
const PARAM_FLIP_Y: c_int = 4;
const UPDATE_FRAME: u64 = 1;

#[repr(C)]
struct Param {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct OpenGlInit {
    get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    context: *mut c_void,
}

#[repr(C)]
struct Framebuffer {
    fbo: c_int,
    width: c_int,
    height: c_int,
    internal_format: c_int,
}

#[derive(Default)]
struct Signal {
    due: Mutex<bool>,
    woken: Condvar,
}

impl Signal {
    fn wake(&self) {
        *lock(&self.due) = true;
        self.woken.notify_one();
    }

    fn wait(&self, at_most: Duration) {
        let due = lock(&self.due);
        let (mut due, _) = self
            .woken
            .wait_timeout_while(due, at_most, |due| !*due)
            .unwrap_or_else(|p| p.into_inner());
        *due = false;
    }
}

pub(crate) struct Renderer {
    quit: Arc<AtomicBool>,
    signal: Arc<Signal>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Renderer {
    /// Returns once the render context exists.
    pub(super) fn start(core: Core, view: isize) -> Result<Self, MpvError> {
        let target = target(view).map_err(|e| MpvError::Launch(format!("video view: {e}")))?;
        // One renderer per view: two would drive one OpenGL context from two threads.
        if !target.claim() {
            return Err(MpvError::Launch("the video view is already in use".into()));
        }
        let quit = Arc::new(AtomicBool::new(false));
        let signal = Arc::new(Signal::default());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (thread_quit, thread_signal) = (quit.clone(), signal.clone());
        let thread = thread::Builder::new()
            .name("rightkit-mpv-render".into())
            .spawn(move || {
                draw(&core, &target, &thread_quit, &thread_signal, &ready_tx);
                target.release();
            })
            .map_err(|e| MpvError::Launch(e.to_string()))?;
        let renderer = Self {
            quit,
            signal,
            thread: Some(thread),
        };
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(renderer),
            Ok(Err(e)) => Err(MpvError::Launch(e)),
            Err(_) => Err(MpvError::Launch("the video renderer did not start".into())),
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
        self.signal.wake();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                eprintln!("rightkit-mpv: the render thread panicked");
            }
        }
    }
}

unsafe extern "C" fn symbol(context: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `context` is the `Library` below, alive while the render context is; mpv passes a C string.
    let (library, name) = unsafe {
        (
            &*context.cast::<libloading::Library>(),
            CStr::from_ptr(name),
        )
    };
    // SAFETY: the address is only handed to mpv, which knows the function's type.
    unsafe { library.get::<*mut c_void>(name.to_bytes_with_nul()) }
        .map_or(std::ptr::null_mut(), |found| *found)
}

unsafe extern "C" fn frame_ready(signal: *mut c_void) {
    // SAFETY: `signal` is the `Signal` held by the render thread until the context is freed.
    unsafe { &*signal.cast::<Signal>() }.wake();
}

fn draw(
    core: &Core,
    target: &Target,
    quit: &AtomicBool,
    signal: &Arc<Signal>,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
) {
    // SAFETY: a system framework, loaded by its fixed path.
    let opengl = match unsafe {
        libloading::Library::new("/System/Library/Frameworks/OpenGL.framework/OpenGL")
    } {
        Ok(library) => library,
        Err(e) => {
            let _ = ready.send(Err(format!("OpenGL: {e}")));
            return;
        }
    };
    target.make_current();
    let mut init = OpenGlInit {
        get_proc_address: symbol,
        context: std::ptr::from_ref(&opengl).cast_mut().cast(),
    };
    let mut params = [
        Param {
            kind: PARAM_API_TYPE,
            data: c"opengl".as_ptr().cast_mut().cast(),
        },
        Param {
            kind: PARAM_OPENGL_INIT,
            data: std::ptr::from_mut(&mut init).cast(),
        },
        Param {
            kind: 0,
            data: std::ptr::null_mut(),
        },
    ];
    let mut context = std::ptr::null_mut();
    // SAFETY: a live player, a parameter list ended by a zero entry, and a current OpenGL context.
    let mut code = 0;
    target.locked(|| {
        code = unsafe {
            (core.api.render_create)(&mut context, core.handle, params.as_mut_ptr().cast())
        };
    });
    if code < 0 {
        let _ = ready.send(Err(format!("video renderer: {}", core.api.describe(code))));
        Target::clear_current();
        return;
    }
    // SAFETY: the context is live, and the signal outlives it (both end with this function).
    unsafe {
        (core.api.render_set_update_callback)(
            context,
            frame_ready,
            Arc::as_ptr(signal).cast_mut().cast(),
        )
    };
    let _ = ready.send(Ok(()));

    let mut drawn = 0;
    while !quit.load(Ordering::SeqCst) {
        signal.wait(Duration::from_millis(50));
        // This thread has no run loop to drain what AppKit autoreleases.
        objc2::rc::autoreleasepool(|_| {
            // SAFETY: a live render context, used only on this thread.
            let due = unsafe { (core.api.render_update)(context) } & UPDATE_FRAME != 0;
            let (width, height, generation) = target.size();
            // A moved or resized view is redrawn even while paused.
            if !due && generation == drawn {
                return;
            }
            drawn = generation;
            let mut framebuffer = Framebuffer {
                fbo: 0,
                width,
                height,
                internal_format: 0,
            };
            let mut flip: c_int = 1;
            let mut params = [
                Param {
                    kind: PARAM_OPENGL_FBO,
                    data: std::ptr::from_mut(&mut framebuffer).cast(),
                },
                Param {
                    kind: PARAM_FLIP_Y,
                    data: std::ptr::from_mut(&mut flip).cast(),
                },
                Param {
                    kind: 0,
                    data: std::ptr::null_mut(),
                },
            ];
            target.locked(|| {
                // SAFETY: the parameters live for the call and the context is current on this thread.
                let code = unsafe { (core.api.render)(context, params.as_mut_ptr().cast()) };
                if code < 0 {
                    return;
                }
                target.flush();
                // SAFETY: a live render context, used only on this thread.
                unsafe { (core.api.render_report_swap)(context) };
            });
        });
    }
    // SAFETY: freed once, on its own thread, with the context still current.
    target.locked(|| unsafe { (core.api.render_free)(context) });
    Target::clear_current();
}
