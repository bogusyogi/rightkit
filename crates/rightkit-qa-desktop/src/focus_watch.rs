use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "macos")]
#[path = "macos_focus.rs"]
mod macos_focus;

type Seen = (usize, usize, Vec<String>);
type Owned = (Vec<u32>, Option<String>);

#[derive(Debug, Clone)]
pub struct FocusReport {
    pub frontmost_before: Option<String>,
    pub frontmost_after: Option<String>,
    pub frontmost_unchanged: bool,
    pub frontmost_states: Vec<String>,
    pub owned_never_frontmost: bool,
    pub owned_frontmost_pids: Vec<u32>,
    pub frontmost_pid_unavailable_samples: usize,
    pub owned_never_frontmost_failure: Option<String>,
}

pub fn frontmost() -> Option<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };
        // SAFETY: GetForegroundWindow takes no arguments and pid is a valid out-pointer for the call.
        unsafe {
            let h = GetForegroundWindow();
            if h.is_null() {
                return None;
            }
            let mut pid = 0u32;
            if GetWindowThreadProcessId(h, &mut pid) == 0 || pid == 0 {
                return None;
            }
            Some(format!("{pid}:{:x}", h as usize))
        }
    }
    #[cfg(target_os = "macos")]
    {
        rightkit_automation::macos::background::frontmost_name()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(windows)]
enum Foreground {
    NoWindow,
    Pid(u32),
    Unreadable,
}

#[cfg(windows)]
fn classify_foreground(window_present: bool, thread_id: u32, pid: u32) -> Foreground {
    if !window_present {
        Foreground::NoWindow
    } else if thread_id == 0 || pid == 0 {
        Foreground::Unreadable
    } else {
        Foreground::Pid(pid)
    }
}

#[cfg(windows)]
fn windows_owned_never_frontmost(
    enforce_owned: bool,
    unreadable_owners: usize,
    observed: &[u32],
) -> bool {
    !enforce_owned || (unreadable_owners == 0 && observed.is_empty())
}

#[cfg(target_os = "macos")]
fn macos_owned_never_frontmost(
    enforce_owned: bool,
    registered: bool,
    measured: usize,
    unmeasured: usize,
    unreadable_owners: usize,
    observed: &[u32],
) -> bool {
    !enforce_owned
        || (registered
            && measured > 0
            && unmeasured == 0
            && unreadable_owners == 0
            && observed.is_empty())
}

fn owned_failure_reason(
    observed: &[u32],
    unavailable: usize,
    registered: bool,
    unmeasured: usize,
) -> String {
    if !observed.is_empty() {
        format!("an owned app process was frontmost (pid {observed:?})")
    } else if unavailable > 0 {
        format!("the foreground owner's pid could not be read in {unavailable} sample(s); the background proof fails closed")
    } else if !registered {
        "the owned executable was never registered before launch, so startup samples could not be attributed".to_string()
    } else if unmeasured > 0 {
        format!("{unmeasured} foreground sample(s) were unmeasurable (name or owned-process inventory unavailable); the background proof fails closed")
    } else {
        "the background proof did not hold".to_string()
    }
}

pub struct FocusWatch {
    seen: Arc<Mutex<Seen>>,
    owned: Arc<Mutex<Owned>>,
    enforce_owned: bool,
    owned_frontmost: Arc<Mutex<Vec<u32>>>,
    unreadable_owners: Arc<AtomicUsize>,
    frontmost_before: Option<String>,
    #[cfg(windows)]
    notifications: Option<hook::Monitor>,
    #[cfg(target_os = "macos")]
    notifications: Option<macos_focus::Monitor>,
    #[cfg(target_os = "macos")]
    foreground_frames: Arc<Mutex<Vec<macos_focus::Frame>>>,
    #[cfg(windows)]
    foreground_pids: Arc<Mutex<Vec<u32>>>,
}

impl FocusWatch {
    pub fn start(enforce_owned: bool) -> FocusWatch {
        let frontmost_before = frontmost();
        let seen: Arc<Mutex<Seen>> = Arc::new(Mutex::new((0, 0, vec![])));
        let owned: Arc<Mutex<Owned>> = Arc::new(Mutex::new((vec![], None)));
        let owned_frontmost = Arc::new(Mutex::new(vec![]));
        let unreadable_owners = Arc::new(AtomicUsize::new(0));
        #[cfg(windows)]
        let foreground_pids = Arc::new(Mutex::new(Vec::new()));
        #[cfg(windows)]
        let notifications = {
            let (seen, owned, observed, unreadable, pids) = (
                seen.clone(),
                owned.clone(),
                owned_frontmost.clone(),
                unreadable_owners.clone(),
                foreground_pids.clone(),
            );
            let failed = unreadable.clone();
            hook::Monitor::start(
                move |hwnd| {
                    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
                    let mut pid = 0;
                    let thread_id = if hwnd.is_null() {
                        0
                    } else {
                        // SAFETY: hwnd is the non-null window handle of the event and pid is a valid out-pointer for the call.
                        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) }
                    };
                    let foreground = classify_foreground(!hwnd.is_null(), thread_id, pid);
                    let mut samples = seen.lock().unwrap_or_else(|e| e.into_inner());
                    match foreground {
                        Foreground::Pid(pid) => {
                            samples.0 += 1;
                            let state = format!("{pid}:{:x}", hwnd as usize);
                            if samples.2.last() != Some(&state) {
                                samples.2.push(state);
                            }
                            let mut history = pids.lock().unwrap_or_else(|e| e.into_inner());
                            if !history.contains(&pid) {
                                history.push(pid);
                            }
                            drop(history);
                            if enforce_owned
                                && owned
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .0
                                    .contains(&pid)
                            {
                                let mut observed =
                                    observed.lock().unwrap_or_else(|e| e.into_inner());
                                if !observed.contains(&pid) {
                                    observed.push(pid);
                                }
                            }
                        }
                        Foreground::NoWindow => samples.1 += 1,
                        Foreground::Unreadable => {
                            samples.1 += 1;
                            unreadable.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                },
                move || {
                    failed.fetch_add(1, Ordering::SeqCst);
                },
            )
        };
        #[cfg(target_os = "macos")]
        let foreground_frames = Arc::new(Mutex::new(Vec::new()));
        #[cfg(target_os = "macos")]
        let notifications = {
            let (seen, owned, observed, history, failed) = (
                seen.clone(),
                owned.clone(),
                owned_frontmost.clone(),
                foreground_frames.clone(),
                unreadable_owners.clone(),
            );
            macos_focus::Monitor::start(
                move |frame| {
                    let mut history = history.lock().unwrap_or_else(|e| e.into_inner());
                    history.push(frame.clone());
                    let ownership = owned.lock().unwrap_or_else(|e| e.into_inner());
                    if enforce_owned
                        && macos_focus::owned_frame(&frame, &ownership.0, ownership.1.as_deref())
                    {
                        if let Some(pid) = frame.pid {
                            let mut observed = observed.lock().unwrap_or_else(|e| e.into_inner());
                            if !observed.contains(&pid) {
                                observed.push(pid);
                            }
                        }
                    }
                    drop(ownership);
                    drop(history);
                    let mut samples = seen.lock().unwrap_or_else(|e| e.into_inner());
                    match frame.name {
                        Some(name) => {
                            samples.0 += 1;
                            if samples.2.last() != Some(&name) {
                                samples.2.push(name);
                            }
                        }
                        None => samples.1 += 1,
                    }
                },
                move || {
                    failed.fetch_add(1, Ordering::SeqCst);
                },
            )
        };
        FocusWatch {
            seen,
            owned,
            enforce_owned,
            owned_frontmost,
            unreadable_owners,
            frontmost_before,
            #[cfg(any(windows, target_os = "macos"))]
            notifications,
            #[cfg(target_os = "macos")]
            foreground_frames,
            #[cfg(windows)]
            foreground_pids,
        }
    }

    pub fn track_primary(&self, pid: u32) {
        let mut owned = self.owned.lock().unwrap_or_else(|e| e.into_inner());
        if !owned.0.contains(&pid) {
            owned.0.push(pid);
        }
        drop(owned);
        #[cfg(target_os = "macos")]
        self.reconcile_macos_history();
        #[cfg(windows)]
        if self.enforce_owned
            && self
                .foreground_pids
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&pid)
        {
            let mut observed = self
                .owned_frontmost
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !observed.contains(&pid) {
                observed.push(pid);
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub fn track_prefix(&self, prefix: String) {
        self.owned.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(prefix);
        self.reconcile_macos_history();
    }

    #[cfg(target_os = "macos")]
    fn reconcile_macos_history(&self) {
        if !self.enforce_owned {
            return;
        }
        let history = self
            .foreground_frames
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let owned = self.owned.lock().unwrap_or_else(|e| e.into_inner());
        let mut observed = self
            .owned_frontmost
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for frame in history.iter() {
            if macos_focus::owned_frame(frame, &owned.0, owned.1.as_deref()) {
                if let Some(pid) = frame.pid {
                    if !observed.contains(&pid) {
                        observed.push(pid);
                    }
                }
            }
        }
    }

    pub fn report(&self) -> FocusReport {
        let after = frontmost();
        let g = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let unavailable = self.unreadable_owners.load(Ordering::SeqCst);
        let steady = g.0 > 0 && g.1 == 0 && g.2.len() == 1 && unavailable == 0;
        #[cfg(target_os = "macos")]
        let steady = steady && {
            let frames = self
                .foreground_frames
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            frames.first().is_some_and(|first| {
                frames
                    .iter()
                    .all(|frame| frame.pid == first.pid && frame.executable == first.executable)
            })
        };
        let observed = self
            .owned_frontmost
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        #[cfg(windows)]
        let owned_never_frontmost =
            windows_owned_never_frontmost(self.enforce_owned, unavailable, &observed);
        #[cfg(target_os = "macos")]
        let registered = self
            .owned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .is_some();
        #[cfg(not(target_os = "macos"))]
        let registered = true;
        #[cfg(target_os = "macos")]
        let owned_never_frontmost = macos_owned_never_frontmost(
            self.enforce_owned,
            registered,
            g.0,
            g.1,
            unavailable,
            &observed,
        );
        #[cfg(not(any(windows, target_os = "macos")))]
        let owned_never_frontmost = !self.enforce_owned;
        let failure = (!owned_never_frontmost)
            .then(|| owned_failure_reason(&observed, unavailable, registered, g.1));
        FocusReport {
            frontmost_unchanged: steady
                && self.frontmost_before.is_some()
                && self.frontmost_before == after,
            frontmost_before: self.frontmost_before.clone(),
            frontmost_after: after,
            frontmost_states: g.2.clone(),
            owned_never_frontmost,
            owned_frontmost_pids: observed,
            frontmost_pid_unavailable_samples: unavailable,
            owned_never_frontmost_failure: failure,
        }
    }

    pub fn finish(&mut self) -> FocusReport {
        self.shutdown();
        self.report()
    }

    fn shutdown(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        drop(self.notifications.take());
    }
}

impl Drop for FocusWatch {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(windows)]
mod hook {
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, INFINITE};
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetForegroundWindow, MsgWaitForMultipleObjects, PeekMessageW,
        EVENT_SYSTEM_FOREGROUND, MSG, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, WINEVENT_OUTOFCONTEXT,
    };

    type Observer = Box<dyn Fn(HWND)>;
    thread_local! {
        static OBSERVER: RefCell<Option<Observer>> = RefCell::new(None);
    }

    unsafe extern "system" fn foreground_event(
        _hook: HWINEVENTHOOK,
        _event: u32,
        hwnd: HWND,
        _object: i32,
        _child: i32,
        _thread: u32,
        _time: u32,
    ) {
        OBSERVER.with(|observer| {
            if let Some(record) = observer.borrow().as_ref() {
                record(hwnd);
            }
        });
    }

    struct StopEvent(usize);
    impl StopEvent {
        fn handle(&self) -> HANDLE {
            self.0 as HANDLE
        }
    }
    impl Drop for StopEvent {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateEventW, is owned by this value and is closed once.
            unsafe {
                CloseHandle(self.handle());
            }
        }
    }

    pub(super) struct Monitor {
        stop: Arc<StopEvent>,
        thread: Option<JoinHandle<()>>,
        failed: Arc<dyn Fn() + Send + Sync>,
    }

    impl Monitor {
        pub(super) fn start(
            record: impl Fn(HWND) + Send + 'static,
            failed: impl Fn() + Send + Sync + 'static,
        ) -> Option<Self> {
            // SAFETY: null attributes and name are valid for CreateEventW; a manual-reset, unsignalled event is requested.
            let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if handle.is_null() {
                failed();
                return None;
            }
            let failed: Arc<dyn Fn() + Send + Sync> = Arc::new(failed);
            let thread_failed = failed.clone();
            let stop = Arc::new(StopEvent(handle as usize));
            let thread_stop = stop.clone();
            let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(0);
            // SAFETY: every call below runs on this one thread, which owns the message queue, the hook and the MSG; the stop handle outlives the loop through thread_stop.
            let thread = std::thread::spawn(move || unsafe {
                let failed = thread_failed;
                OBSERVER.with(|observer| *observer.borrow_mut() = Some(Box::new(record)));
                let mut message: MSG = std::mem::zeroed();
                PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                let hook = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    std::ptr::null_mut(),
                    Some(foreground_event),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                if hook.is_null() {
                    failed();
                    OBSERVER.with(|observer| observer.borrow_mut().take());
                    let _ = ready_tx.send(());
                    return;
                }
                foreground_event(
                    hook,
                    EVENT_SYSTEM_FOREGROUND,
                    GetForegroundWindow(),
                    0,
                    0,
                    0,
                    0,
                );
                let _ = ready_tx.send(());
                let stop_handle = thread_stop.handle();
                loop {
                    let wake = MsgWaitForMultipleObjects(1, &stop_handle, 0, INFINITE, QS_ALLINPUT);
                    if wake != WAIT_OBJECT_0 && wake != WAIT_OBJECT_0 + 1 {
                        failed();
                        break;
                    }
                    while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&message);
                    }
                    if wake == WAIT_OBJECT_0 {
                        break;
                    }
                }
                if UnhookWinEvent(hook) == 0 {
                    failed();
                }
                foreground_event(
                    hook,
                    EVENT_SYSTEM_FOREGROUND,
                    GetForegroundWindow(),
                    0,
                    0,
                    0,
                    0,
                );
                OBSERVER.with(|observer| observer.borrow_mut().take());
            });
            let monitor = Self {
                stop,
                thread: Some(thread),
                failed,
            };
            if ready_rx.recv().is_err() {
                drop(monitor);
                return None;
            }
            Some(monitor)
        }
    }

    impl Drop for Monitor {
        fn drop(&mut self) {
            // SAFETY: the handle is a live event owned by self.stop.
            unsafe {
                SetEvent(self.stop.handle());
            }
            if let Some(thread) = self.thread.take() {
                if thread.join().is_err() {
                    (self.failed)();
                }
            }
        }
    }
}
