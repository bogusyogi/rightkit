use crate::service::input::{
    dispatch_before, partly, run_before, Button, KeyEv, Mouse, MouseEv, ORDER_BUDGET,
};
use crate::service::page::Page;
use std::cell::Cell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::Runtime;

type Id = *mut c_void;
type Sel = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct NSPoint {
    x: f64,
    y: f64,
}

#[link(name = "objc")]
extern "C" {
    #[link_name = "objc_getClass"]
    fn objc_get_class(name: *const c_char) -> Id;
    #[link_name = "sel_registerName"]
    fn sel_register_name(name: *const c_char) -> Sel;
    #[link_name = "objc_msgSend"]
    fn objc_msg_send();
    #[link_name = "objc_getAssociatedObject"]
    fn objc_get_associated_object(obj: Id, key: *const c_void) -> Id;
    #[link_name = "objc_setAssociatedObject"]
    fn objc_set_associated_object(obj: Id, key: *const c_void, value: Id, policy: usize);
    #[link_name = "class_getClassMethod"]
    fn class_get_class_method(class: Id, name: Sel) -> Id;
    #[link_name = "class_getInstanceMethod"]
    fn class_get_instance_method(class: Id, name: Sel) -> Id;
    #[link_name = "method_getImplementation"]
    fn method_get_implementation(method: Id) -> *const c_void;
    #[link_name = "method_setImplementation"]
    fn method_set_implementation(method: Id, imp: *const c_void) -> *const c_void;
    #[link_name = "object_getClass"]
    fn object_get_class(obj: Id) -> Id;
    #[link_name = "class_addMethod"]
    fn class_add_method(class: Id, name: Sel, imp: *const c_void, types: *const c_char) -> bool;
    #[link_name = "method_getTypeEncoding"]
    fn method_get_type_encoding(method: Id) -> *const c_char;
    #[cfg(target_arch = "x86_64")]
    #[link_name = "objc_msgSend_stret"]
    fn objc_msg_send_stret();
    #[link_name = "_NSConcreteStackBlock"]
    static NS_CONCRETE_STACK_BLOCK: *const c_void;
}
#[link(name = "AppKit", kind = "framework")]
extern "C" {}
#[link(name = "Foundation", kind = "framework")]
extern "C" {}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    #[link_name = "CGEventCreateScrollWheelEvent2"]
    fn cg_event_create_scroll_wheel_event2(
        src: *const c_void,
        unit: u32,
        n: u32,
        a: i32,
        b: i32,
        c: i32,
    ) -> *const c_void;
    #[link_name = "CGEventSetLocation"]
    fn cg_event_set_location(e: *const c_void, p: NSPoint);
    #[link_name = "CGMainDisplayID"]
    fn cg_main_display_id() -> u32;
    #[link_name = "CGDisplayPixelsHigh"]
    fn cg_display_pixels_high(d: u32) -> usize;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    #[link_name = "CFRelease"]
    fn cf_release(c: *const c_void);
}

unsafe fn class(n: &str) -> Id {
    let c = CString::new(n).unwrap();
    objc_get_class(c.as_ptr())
}
unsafe fn sel(n: &str) -> Sel {
    let c = CString::new(n).unwrap();
    sel_register_name(c.as_ptr())
}

macro_rules! msg {
    (NSRect; $obj:expr, $sel:expr $(, $t:ty = $a:expr)*) => {{
        #[cfg(target_arch = "x86_64")]
        {
            let mut rect = std::mem::MaybeUninit::<NSRect>::uninit();
            let f = std::mem::transmute::<
                *const c_void,
                unsafe extern "C" fn(*mut NSRect, Id, Sel $(, $t)*),
            >(objc_msg_send_stret as *const c_void);
            f(rect.as_mut_ptr(), $obj, sel($sel) $(, $a)*);
            rect.assume_init()
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let f = std::mem::transmute::<
                *const c_void,
                unsafe extern "C" fn(Id, Sel $(, $t)*) -> NSRect,
            >(objc_msg_send as *const c_void);
            f($obj, sel($sel) $(, $a)*)
        }
    }};
    ((); $obj:expr, $sel:expr $(, $t:ty = $a:expr)*) => {{
        let f = std::mem::transmute::<
            *const c_void,
            unsafe extern "C" fn(Id, Sel $(, $t)*),
        >(objc_msg_send as *const c_void);
        f($obj, sel($sel) $(, $a)*)
    }};
    ($ret:ty; $obj:expr, $sel:expr $(, $t:ty = $a:expr)*) => {{
        let f = std::mem::transmute::<
            *const c_void,
            unsafe extern "C" fn(Id, Sel $(, $t)*) -> $ret,
        >(objc_msg_send as *const c_void);
        f($obj, sel($sel) $(, $a)*)
    }};
}

unsafe fn nsstring(s: &str) -> Id {
    let c = CString::new(s.replace('\0', "")).unwrap();
    msg!(Id; class("NSString"), "stringWithUTF8String:", *const c_char = c.as_ptr())
}
unsafe fn utf8(s: Id) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let p = msg!(*const c_char; s, "UTF8String");
    (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
}
unsafe fn uptime() -> f64 {
    msg!(f64; msg!(Id; class("NSProcessInfo"), "processInfo"), "systemUptime")
}

thread_local! {
    static POINTER_BUTTONS: Cell<Option<usize>> = const { Cell::new(None) };
    static POINTER_VIEW: Cell<Id> = const { Cell::new(std::ptr::null_mut()) };
}
static POINTER_HOOKS: OnceLock<Result<(), String>> = OnceLock::new();
static ORIGINAL_BUTTONS: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_INPUT_CONTEXT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn pressed_mouse_buttons(obj: Id, selector: Sel) -> usize {
    if let Ok(Some(buttons)) = POINTER_BUTTONS.try_with(Cell::get) {
        return buttons;
    }

    unsafe {
        let imp = ORIGINAL_BUTTONS.load(Ordering::Acquire);
        let original = std::mem::transmute::<usize, unsafe extern "C" fn(Id, Sel) -> usize>(imp);
        original(obj, selector)
    }
}

extern "C" fn pointer_input_context(obj: Id, selector: Sel) -> Id {
    if POINTER_VIEW.try_with(Cell::get).ok() == Some(obj) {
        return std::ptr::null_mut();
    }
    unsafe {
        let original = std::mem::transmute::<usize, unsafe extern "C" fn(Id, Sel) -> Id>(
            ORIGINAL_INPUT_CONTEXT.load(Ordering::Acquire),
        );
        original(obj, selector)
    }
}

struct PointerButtons(Option<usize>, Id);
impl PointerButtons {
    unsafe fn enter(wk: Id, buttons: usize) -> Result<Self, String> {
        let hooks = POINTER_HOOKS.get_or_init(|| {
            let method = class_get_class_method(class("NSEvent"), sel("pressedMouseButtons"));
            let view_class = object_get_class(wk);
            let context = class_get_instance_method(view_class, sel("inputContext"));
            if method.is_null() || context.is_null() {
                return Err("AppKit pointer state methods unavailable".into());
            }
            let imp = method_get_implementation(method);
            let context_imp = method_get_implementation(context);
            if imp.is_null() || context_imp.is_null() {
                return Err("AppKit pointer state has no implementation".into());
            }
            ORIGINAL_BUTTONS.store(imp as usize, Ordering::Release);
            ORIGINAL_INPUT_CONTEXT.store(context_imp as usize, Ordering::Release);
            method_set_implementation(method, pressed_mouse_buttons as *const c_void);
            if !class_add_method(
                view_class,
                sel("inputContext"),
                pointer_input_context as *const c_void,
                method_get_type_encoding(context),
            ) {
                method_set_implementation(context, pointer_input_context as *const c_void);
            }
            Ok(())
        });
        hooks.as_ref().map_err(Clone::clone)?;
        Ok(Self(
            POINTER_BUTTONS.with(|state| state.replace(Some(buttons))),
            POINTER_VIEW.with(|state| state.replace(wk)),
        ))
    }
}
impl Drop for PointerButtons {
    fn drop(&mut self) {
        POINTER_BUTTONS.with(|state| state.set(self.0));
        POINTER_VIEW.with(|state| state.set(self.1));
    }
}

fn mouse_spec(kind: Mouse, button: Button) -> (u64, &'static str, f32, usize) {
    match (kind, button) {
        (Mouse::Down, Button::Left) => (1, "mouseDown:", 1.0, 1),
        (Mouse::Up, Button::Left) => (2, "mouseUp:", 0.0, 0),
        (Mouse::Down, Button::Right) => (3, "rightMouseDown:", 1.0, 2),
        (Mouse::Up, Button::Right) => (4, "rightMouseUp:", 0.0, 0),

        (Mouse::Move, _) => (6, "mouseDragged:", 0.0, 0),
        (Mouse::Drag, Button::Left) => (6, "mouseDragged:", 1.0, 1),
        (Mouse::Drag, Button::Right) => (7, "rightMouseDragged:", 1.0, 2),
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRect {
    origin: NSPoint,
    size: NSSize,
}

const CSS_VIEWPORT: &str = "innerWidth + ',' + innerHeight";
const VIEWPORT_TIMEOUT: Duration = Duration::from_secs(2);

fn parse_css_viewport(s: &str) -> Result<(f64, f64), String> {
    let invalid = || format!("invalid CSS viewport readback: {s:?}");
    let (w, h) = s.split_once(',').ok_or_else(invalid)?;
    let size: (f64, f64) = (
        w.trim().parse().map_err(|_| invalid())?,
        h.trim().parse().map_err(|_| invalid())?,
    );
    if !size.0.is_finite() || !size.1.is_finite() || size.0 < 0.0 || size.1 < 0.0 {
        return Err(invalid());
    }
    Ok(size)
}

fn poll_css_viewport(
    target: Option<(f64, f64)>,
    mut read: impl FnMut(Duration) -> Result<(f64, f64), String>,
    mut elapsed: impl FnMut() -> Duration,
    mut wait: impl FnMut(Duration),
) -> Result<(f64, f64), String> {
    let mut measured = None;
    let mut last_error = None;
    loop {
        let remaining = VIEWPORT_TIMEOUT.saturating_sub(elapsed());
        if remaining.is_zero() {
            let requested = target
                .map(|(w, h)| format!("requested {w}x{h}, "))
                .unwrap_or_default();
            let actual = measured
                .map(|(w, h)| format!("measured {w}x{h}"))
                .unwrap_or_else(|| "no CSS viewport measurement".into());
            let error = last_error.map(|e| format!("; {e}")).unwrap_or_default();
            return Err(format!(
                "CSS viewport readback timed out: {requested}{actual}{error}"
            ));
        }
        match read(remaining.min(Duration::from_millis(250))) {
            Ok(size) => {
                measured = Some(size);
                if size.0 > 0.0 && size.1 > 0.0 && target.is_none_or(|t| size == t) {
                    return Ok(size);
                }
            }
            Err(e) => last_error = Some(e),
        }
        wait(Duration::from_millis(20).min(VIEWPORT_TIMEOUT.saturating_sub(elapsed())));
    }
}

fn wait_css_viewport<R: Runtime>(
    win: &Page<R>,
    target: Option<(f64, f64)>,
) -> Result<(f64, f64), String> {
    let start = Instant::now();
    poll_css_viewport(
        target,
        |timeout| parse_css_viewport(&eval_with_timeout(win, CSS_VIEWPORT, timeout)?),
        || start.elapsed(),
        std::thread::sleep,
    )
}

thread_local! {
    static UNCONSTRAINED: Cell<Id> = const { Cell::new(std::ptr::null_mut()) };
}

static ORIGINAL_CONSTRAIN: AtomicUsize = AtomicUsize::new(0);

static HIDDEN_VIEWPORT: u8 = 0;

unsafe fn retain_hidden_viewport_constraint(window: Id) {
    let marker = if !msg!(bool; window, "isVisible") {
        msg!(Id; class("NSNumber"), "numberWithBool:", bool = true)
    } else {
        std::ptr::null_mut()
    };

    objc_set_associated_object(
        window,
        &HIDDEN_VIEWPORT as *const u8 as *const c_void,
        marker,
        1,
    );
}

extern "C" fn constrain_frame(obj: Id, selector: Sel, rect: NSRect, screen: Id) -> NSRect {
    if UNCONSTRAINED.try_with(Cell::get).ok() == Some(obj) {
        return rect;
    }
    unsafe {
        if !objc_get_associated_object(obj, &HIDDEN_VIEWPORT as *const u8 as *const c_void)
            .is_null()
            && !msg!(bool; obj, "isVisible")
        {
            return rect;
        }

        let imp = ORIGINAL_CONSTRAIN.load(Ordering::Acquire);
        if imp == 0 {
            return rect;
        }
        let original =
            std::mem::transmute::<usize, unsafe extern "C" fn(Id, Sel, NSRect, Id) -> NSRect>(imp);
        original(obj, selector, rect, screen)
    }
}

struct UnconstrainedWindow(Id);
impl UnconstrainedWindow {
    unsafe fn enter(window: Id) -> Result<Self, String> {
        let selector = sel("constrainFrameRect:toScreen:");
        let method = class_get_instance_method(class("NSWindow"), selector);
        if method.is_null() {
            return Err("NSWindow frame constraint method unavailable".into());
        }
        if ORIGINAL_CONSTRAIN.load(Ordering::Acquire) == 0 {
            let imp = method_get_implementation(method);
            if imp.is_null() {
                return Err("NSWindow frame constraint has no implementation".into());
            }
            ORIGINAL_CONSTRAIN.store(imp as usize, Ordering::Release);
            method_set_implementation(method, constrain_frame as *const c_void);
        }
        Ok(Self(UNCONSTRAINED.with(|state| state.replace(window))))
    }
}
impl Drop for UnconstrainedWindow {
    fn drop(&mut self) {
        UNCONSTRAINED.with(|state| state.set(self.0));
    }
}

pub fn read_viewport<R: Runtime>(win: &Page<R>, timeout: Duration) -> Result<(f64, f64), String> {
    parse_css_viewport(&eval_with_timeout(win, CSS_VIEWPORT, timeout)?)
}

pub fn requires_exact_size<R: Runtime>(win: &Page<R>) -> Result<bool, String> {
    on_view(win, |wk| unsafe {
        let window = msg!(Id; wk, "window");
        if window.is_null() {
            return Err("webview has no window".to_string());
        }
        Ok(!msg!(bool; window, "isVisible"))
    })?
}

pub fn apply_viewport<R: Runtime>(win: &Page<R>, width: u32, height: u32) -> Result<(), String> {
    let target = (width as f64, height as f64);
    let viewport = wait_css_viewport(win, None)?;
    on_view(win, move |wk| unsafe {
        let window = msg!(Id; wk, "window");
        if window.is_null() {
            return Err("webview has no window".to_string());
        }
        let bounds = msg!(NSRect; wk, "bounds");
        let mut view_frame = msg!(NSRect; wk, "frame");
        let frame = msg!(NSRect; window, "frame");
        let mut content = msg!(NSRect; window, "contentRectForFrameRect:", NSRect = frame);
        let scale = bounds.size.width / viewport.0;
        let dw = (target.0 - viewport.0) * scale;
        let dh = (target.1 - viewport.1) * scale;
        content.size.width += dw;
        content.size.height += dh;
        view_frame.size.width += dw;
        view_frame.size.height += dh;
        if !scale.is_finite()
            || scale <= 0.0
            || view_frame.size.width <= 0.0
            || view_frame.size.height <= 0.0
        {
            return Err("invalid native webview bounds for viewport resize".into());
        }
        let frame = msg!(NSRect; window, "frameRectForContentRect:", NSRect = content);
        {
            let _scope = UnconstrainedWindow::enter(window)?;
            retain_hidden_viewport_constraint(window);

            msg!((); window, "setFrame:display:", NSRect = frame, bool = false);
        }

        let content_view = msg!(Id; window, "contentView");
        msg!((); content_view, "layoutSubtreeIfNeeded");
        msg!((); wk, "setFrame:", NSRect = view_frame);
        msg!((); wk, "layoutSubtreeIfNeeded");
        Ok::<(), String>(())
    })??;

    Ok(())
}

unsafe fn window_point(wk: Id, viewport: Option<(f64, f64)>, x: f64, y: f64) -> NSPoint {
    let b = msg!(NSRect; wk, "bounds");
    let (scale, top) = match viewport {
        Some((w, h)) if w > 0.0 && h > 0.0 => {
            let scale = b.size.width / w;
            (scale, (b.size.height - h * scale).max(0.0))
        }
        _ => (1.0, 0.0),
    };
    let p = NSPoint {
        x: b.origin.x + x * scale,
        y: b.origin.y + top + y * scale,
    };
    msg!(NSPoint; wk, "convertPoint:toView:", NSPoint = p, Id = std::ptr::null_mut())
}

fn on_view<R: Runtime, T: Send + 'static>(
    win: &Page<R>,
    f: impl FnOnce(Id) -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = channel();
    win.with_webview(move |pv| {
        if !unsafe { msg!(bool; class("NSThread"), "isMainThread") } {
            let _ = tx.send(Err("AppKit control requires the main thread".into()));
            return;
        }
        let _ = tx.send(Ok(f(pv.inner())));
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| "webview call timed out".to_string())?
}

/// As `on_view`, but `f` runs only if the main thread reaches it within `wait`.
fn on_view_before<R: Runtime, T: Send + 'static>(
    win: &Page<R>,
    wait: Duration,
    f: impl FnOnce(Id) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    run_before(
        wait,
        |job| {
            win.with_webview(move |pv| job(pv.inner()))
                .map_err(|e| e.to_string())
        },
        move |wk| {
            if !unsafe { msg!(bool; class("NSThread"), "isMainThread") } {
                return Err("AppKit control requires the main thread".to_string());
            }
            f(wk)
        },
    )?
}

pub fn focus_window<R: Runtime>(win: &Page<R>) -> Result<String, String> {
    on_view(win, |wk| unsafe {
        let window = msg!(Id; wk, "window");
        if window.is_null() {
            return Err("webview has no window".to_string());
        }
        let responder = msg!(bool; window, "makeFirstResponder:", Id = wk);
        if !responder {
            return Err("webview did not accept first responder".to_string());
        }
        Ok("webview focused (no app activation, no window ordering)".into())
    })?
}

unsafe fn dispatch_mouse(wk: Id, viewport: Option<(f64, f64)>, e: &MouseEv) -> Result<(), String> {
    let window = msg!(Id; wk, "window");
    if window.is_null() {
        return Err("webview has no window".to_string());
    }
    let wp = window_point(wk, viewport, e.x, e.y);

    let (ty, handler, pressure, buttons) = mouse_spec(e.kind, e.button);
    let ev = msg!(Id; class("NSEvent"),
        "mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:",
        u64 = ty, NSPoint = wp, u64 = e.flags, f64 = uptime(), i64 = msg!(i64; window, "windowNumber"),
        Id = std::ptr::null_mut(), i64 = 0, i64 = e.clicks, f32 = pressure);
    if ev.is_null() {
        return Err("NSEvent creation failed".to_string());
    }
    let _buttons = PointerButtons::enter(wk, buttons)?;
    msg!((); wk, handler, Id = ev);
    Ok(())
}

/// Send pointer events, for a caller that has read the viewport and has a deadline.
pub fn dispatch_batch<R: Runtime>(
    win: &Page<R>,
    viewport: Option<(f64, f64)>,
    evs: &[MouseEv],
    wait: Duration,
) -> Result<(), String> {
    let evs = evs.to_vec();
    on_view_before(win, wait, move |wk| unsafe {
        for (i, e) in evs.iter().enumerate() {
            dispatch_mouse(wk, viewport, e).map_err(|error| match i {
                0 => error,
                _ => partly(error),
            })?;
        }
        Ok(())
    })
}

unsafe fn dispatch_key(
    wk: Id,
    down: bool,
    code: u16,
    chars: &str,
    flags: u64,
) -> Result<(), String> {
    let window = msg!(Id; wk, "window");
    if window.is_null() {
        return Err("webview has no window".to_string());
    }
    let s = nsstring(chars);
    let ev = msg!(Id; class("NSEvent"),
        "keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:",
        u64 = if down { 10 } else { 11 }, NSPoint = NSPoint { x: 0.0, y: 0.0 }, u64 = flags, f64 = uptime(),
        i64 = msg!(i64; window, "windowNumber"), Id = std::ptr::null_mut(), Id = s, Id = s, u8 = 0, u16 = code);
    if ev.is_null() {
        return Err("NSEvent creation failed".to_string());
    }
    msg!((); wk, if down { "keyDown:" } else { "keyUp:" }, Id = ev);
    Ok(())
}

/// AppKit draws a tooltip as a window of its own, on the screen even when the app's window is not. In a hidden session that
/// window is never ordered in: every route of AppKit ends there, while the methods before it differ between systems (macOS
/// 27 shows a tooltip from its timer without `displayToolTip:`). `orderWindow:relativeTo:` stays, as it also takes one away.
pub fn mute_tooltips() {
    unsafe extern "C" fn stay_out(_: Id, _: Sel, _: Id) {}
    unsafe {
        let panel = class("NSToolTipPanel");
        for order in [
            "orderFront:",
            "orderFrontRegardless",
            "makeKeyAndOrderFront:",
        ] {
            let inherited = class_get_instance_method(panel, sel(order));
            if !inherited.is_null() {
                let types = method_get_type_encoding(inherited);
                class_add_method(panel, sel(order), stay_out as *const c_void, types);
            }
        }
    }
}

/// Whether a tooltip's window comes on when it is ordered in. It lies far outside every screen, so nobody sees it.
#[cfg(feature = "live-window-test")]
pub fn tooltip_panel_shows<R: Runtime>(win: &Page<R>) -> Result<bool, String> {
    on_view(win, |_| unsafe {
        let manager = msg!(Id; class("NSToolTipManager"), "sharedToolTipManager");
        let panel = msg!(Id; manager, "_newToolTipWindow");
        msg!((); panel, "setFrameOrigin:", NSPoint = NSPoint { x: -30_000.0, y: -30_000.0 });
        msg!((); panel, "orderFront:", Id = std::ptr::null_mut());
        let shows = msg!(bool; panel, "isVisible");
        msg!((); panel, "orderOut:", Id = std::ptr::null_mut());
        shows
    })
}

/// How many tooltips of this process are on the screen. `soon` first makes AppKit show the next one after a tenth of a
/// second, and also while the app is not the active one.
#[cfg(feature = "live-window-test")]
pub fn tooltips_shown<R: Runtime>(win: &Page<R>, soon: bool) -> Result<usize, String> {
    on_view(win, move |view| unsafe {
        if soon {
            let window = msg!(Id; view, "window");
            msg!((); window, "setAllowsToolTipsWhenApplicationIsInactive:", bool = true);
            let manager = msg!(Id; class("NSToolTipManager"), "sharedToolTipManager");
            msg!((); manager, "setInitialToolTipDelay:", f64 = 0.1);
        }
        let windows = msg!(Id; msg!(Id; class("NSApplication"), "sharedApplication"), "windows");
        let count = msg!(usize; windows, "count");
        (0..count)
            .filter(|&at| {
                let window = msg!(Id; windows, "objectAtIndex:", usize = at);
                let name = utf8(msg!(Id; window, "className")).unwrap_or_default();
                name.contains("ToolTip") && msg!(bool; window, "isVisible")
            })
            .count()
    })
}

/// What decides whether AppKit shows a tooltip, for the message of a failed test.
#[cfg(feature = "live-window-test")]
pub fn tooltip_state<R: Runtime>(win: &Page<R>) -> Result<String, String> {
    on_view(win, |view| unsafe {
        let app = msg!(Id; class("NSApplication"), "sharedApplication");
        let manager = msg!(Id; class("NSToolTipManager"), "sharedToolTipManager");
        let window = msg!(Id; view, "window");
        let mouse = msg!(NSPoint; class("NSEvent"), "mouseLocation");
        let windows = msg!(Id; app, "windows");
        let names: Vec<String> = (0..msg!(usize; windows, "count"))
            .map(|at| {
                let each = msg!(Id; windows, "objectAtIndex:", usize = at);
                let name = utf8(msg!(Id; each, "className")).unwrap_or_default();
                format!("{name}:{}", msg!(bool; each, "isVisible"))
            })
            .collect();
        format!(
            "active {}, window visible {} key {}, tooltips on the view {}, pointer {},{}, windows {names:?}",
            msg!(bool; app, "isActive"),
            msg!(bool; window, "isVisible"),
            msg!(bool; window, "isKeyWindow"),
            msg!(bool; manager, "viewHasToolTips:", Id = view),
            mouse.x,
            mouse.y,
        )
    })
}

/// Do an edit of the responder chain on the web view itself. In the key window the Edit menu has done it already.
pub fn edit_unless_key<R: Runtime>(win: &Page<R>, edit: &'static str) -> Result<(), String> {
    on_view_before(win, ORDER_BUDGET, move |wk| unsafe {
        let window = msg!(Id; wk, "window");
        if window.is_null() {
            return Err("webview has no window".to_string());
        }
        if msg!(bool; window, "isKeyWindow") {
            return Ok(());
        }
        msg!((); wk, edit, Id = std::ptr::null_mut());
        Ok(())
    })
}

pub fn keys<R: Runtime>(win: &Page<R>, evs: &[KeyEv]) -> Result<(), String> {
    keys_within(win, evs, ORDER_BUDGET)
}

/// Send key events only if the main thread takes them within `wait`: a key that fired after the
/// caller was told it had failed would be sent twice.
pub fn keys_within<R: Runtime>(win: &Page<R>, evs: &[KeyEv], wait: Duration) -> Result<(), String> {
    let evs = evs.to_vec();
    on_view_before(win, wait, move |wk| unsafe {
        for (i, e) in evs.iter().enumerate() {
            let KeyEv::Key {
                down,
                code,
                chars,
                flags,
            } = e;
            dispatch_key(wk, *down, *code, chars, *flags).map_err(|error| match i {
                0 => error,
                _ => partly(error),
            })?;
        }
        Ok(())
    })
}

pub fn wheel<R: Runtime>(win: &Page<R>, x: f64, y: f64, dx: f64, dy: f64) -> Result<(), String> {
    let deadline = Instant::now() + ORDER_BUDGET;
    dispatch_before(
        &move || deadline.saturating_duration_since(Instant::now()),
        |wait| read_viewport(win, wait).ok(),
        |viewport, wait| {
            on_view_before(win, wait, move |wk| unsafe {
                let window = msg!(Id; wk, "window");
                if window.is_null() {
                    return Err("webview has no window".to_string());
                }
                let wp = window_point(wk, viewport, x, y);
                let top = cg_display_pixels_high(cg_main_display_id()) as f64;

                let cg = cg_event_create_scroll_wheel_event2(
                    std::ptr::null(),
                    0,
                    2,
                    (-dy) as i32,
                    (-dx) as i32,
                    0,
                );
                if cg.is_null() {
                    return Err("CGEvent creation failed".to_string());
                }

                cg_event_set_location(
                    cg,
                    NSPoint {
                        x: wp.x,
                        y: top - wp.y,
                    },
                );
                let ev = msg!(Id; class("NSEvent"), "eventWithCGEvent:", *const c_void = cg);
                cf_release(cg);
                if ev.is_null() {
                    return Err("NSEvent from CGEvent failed".to_string());
                }
                msg!((); wk, "scrollWheel:", Id = ev);
                Ok(())
            })
        },
    )
}

#[repr(C)]
struct Desc {
    reserved: usize,
    size: usize,
}
#[repr(C)]
struct Blk {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: *const c_void,
    desc: *const Desc,
    data: *mut c_void,
}
static DESC: Desc = Desc {
    reserved: 0,
    size: std::mem::size_of::<Blk>(),
};

unsafe fn block(invoke: *const c_void, data: *mut c_void) -> Blk {
    Blk {
        isa: &raw const NS_CONCRETE_STACK_BLOCK as *const c_void,
        flags: 0,
        reserved: 0,
        invoke,
        desc: &DESC,
        data,
    }
}

extern "C" fn eval_done(blk: *mut Blk, result: Id, err: Id) {
    unsafe {
        let tx = Box::from_raw((*blk).data as *mut Sender<Result<String, String>>);
        let out = if !err.is_null() {
            Err(utf8(msg!(Id; err, "localizedDescription"))
                .unwrap_or_else(|| "javascript error".into()))
        } else if !result.is_null() && msg!(bool; result, "isKindOfClass:", Id = class("NSString"))
        {
            Ok(utf8(result).unwrap_or_default())
        } else {
            Ok(String::new())
        };
        let _ = tx.send(out);
    }
}

/// Runs a script without making it a user gesture. The public calls do: the page then sees a click
/// while the script runs, and a real click made just before it stops counting afterwards.
/// `body` says that `js` is the body of an async function.
unsafe fn run_script(wk: Id, js: &str, body: bool, done: *mut Blk) {
    const QUIET: &str = "_evaluateJavaScript:asAsyncFunction:withSourceURL:withArguments:forceUserGesture:inFrame:inWorld:completionHandler:";
    let nil: Id = std::ptr::null_mut();
    let world = msg!(Id; class("WKContentWorld"), "pageWorld");
    let args = msg!(Id; class("NSDictionary"), "dictionary");
    if msg!(bool; wk, "respondsToSelector:", Sel = sel(QUIET)) {
        msg!((); wk, QUIET, Id = nsstring(js), bool = body, Id = nil, Id = args, bool = false,
            Id = nil, Id = world, *mut Blk = done);
    } else if body {
        msg!((); wk, "callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:",
            Id = nsstring(js), Id = args, Id = nil, Id = world, *mut Blk = done);
    } else {
        msg!((); wk, "evaluateJavaScript:completionHandler:", Id = nsstring(js), *mut Blk = done);
    }
}

pub fn eval<R: Runtime>(win: &Page<R>, js: &str) -> Result<String, String> {
    eval_with_timeout(win, js, Duration::from_secs(15))
}

pub fn eval_with_timeout<R: Runtime>(
    win: &Page<R>,
    js: &str,
    timeout: Duration,
) -> Result<String, String> {
    let (tx, rx) = channel::<Result<String, String>>();
    let js = js.to_string();
    win.with_webview(move |pv| unsafe {
        let wk = pv.inner();
        let data = Box::into_raw(Box::new(tx)) as *mut c_void;
        let mut b = block(eval_done as *const c_void, data);
        run_script(wk, &js, false, &mut b);
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(timeout)
        .map_err(|_| "eval timed out".to_string())?
}

pub fn wait_slice<R: Runtime>(
    win: &Page<R>,
    expr: &str,
    timeout: Duration,
) -> Result<String, String> {
    let (tx, rx) = channel::<Result<String, String>>();
    let body = format!("return {expr};");
    win.with_webview(move |pv| unsafe {
        let wk = pv.inner();
        let data = Box::into_raw(Box::new(tx)) as *mut c_void;
        let mut b = block(eval_done as *const c_void, data);
        run_script(wk, &body, true, &mut b);
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(timeout)
        .map_err(|_| "wait slice timed out".to_string())?
}

struct Chain {
    tx: Sender<Result<(Vec<u8>, u64), String>>,
    wk: Id,
    restore: String,
    masked: Result<u64, String>,
    png: Option<Result<Vec<u8>, String>>,
}

unsafe fn chain_eval(chain: *mut Chain, js: &str, done: extern "C" fn(*mut Blk, Id, Id)) {
    let mut b = block(done as *const c_void, chain as *mut c_void);
    run_script((*chain).wk, js, false, &mut b);
}

fn eval_outcome(result: Id, err: Id) -> Result<String, String> {
    unsafe {
        if !err.is_null() {
            Err(utf8(msg!(Id; err, "localizedDescription"))
                .unwrap_or_else(|| "javascript error".into()))
        } else if !result.is_null() && msg!(bool; result, "isKindOfClass:", Id = class("NSString"))
        {
            Ok(utf8(result).unwrap_or_default())
        } else {
            Ok(String::new())
        }
    }
}

extern "C" fn chain_hidden(blk: *mut Blk, result: Id, err: Id) {
    unsafe {
        let chain = (*blk).data as *mut Chain;
        let out = eval_outcome(result, err);

        (*chain).masked = out.and_then(|s| {
            s.trim()
                .trim_matches('"')
                .parse()
                .map_err(|_| format!("masking script returned {s:?}"))
        });
        if (*chain).masked.is_err() {
            let restore = (*chain).restore.clone();
            chain_eval(chain, &restore, chain_restored);
            return;
        }
        let config = msg!(Id; class("WKSnapshotConfiguration"), "new");
        let bounds = msg!(NSRect; (*chain).wk, "bounds");
        msg!((); config, "setRect:", NSRect = bounds);
        let mut b = block(chain_shot as *const c_void, chain as *mut c_void);
        msg!((); (*chain).wk, "takeSnapshotWithConfiguration:completionHandler:", Id = config, *mut Blk = &mut b);
        msg!((); config, "release");
    }
}

fn encode_png(image: Id, err: Id) -> Result<Vec<u8>, String> {
    unsafe {
        if image.is_null() || !err.is_null() {
            return Err(utf8(msg!(Id; err, "localizedDescription"))
                .unwrap_or_else(|| "snapshot failed".into()));
        }
        let tiff = msg!(Id; image, "TIFFRepresentation");
        let rep = msg!(Id; class("NSBitmapImageRep"), "imageRepWithData:", Id = tiff);
        let png = msg!(Id; rep, "representationUsingType:properties:", u64 = 4, Id = std::ptr::null_mut());
        if png.is_null() {
            return Err("png encode failed".to_string());
        }
        let len = msg!(usize; png, "length");
        let p = msg!(*const u8; png, "bytes");
        Ok(std::slice::from_raw_parts(p, len).to_vec())
    }
}

extern "C" fn chain_shot(blk: *mut Blk, image: Id, err: Id) {
    unsafe {
        let chain = (*blk).data as *mut Chain;
        (*chain).png = Some(encode_png(image, err));
        let restore = (*chain).restore.clone();
        chain_eval(chain, &restore, chain_restored);
    }
}

extern "C" fn chain_restored(blk: *mut Blk, result: Id, err: Id) {
    unsafe {
        let chain = Box::from_raw((*blk).data as *mut Chain);
        let restored = eval_outcome(result, err);
        let Chain {
            tx, masked, png, ..
        } = *chain;
        let out = match (masked, png, restored) {
            (Err(e), _, _) => Err(format!("screenshot masking failed ({e}); capture refused")),
            (Ok(_), _, Err(e)) => Err(format!("could not restore masked elements: {e}")),
            (Ok(_), Some(Err(e)), _) => Err(e),
            (Ok(n), Some(Ok(png)), Ok(_)) => Ok((png, n)),
            (Ok(_), None, _) => Err("snapshot never ran".to_string()),
        };
        let _ = tx.send(out);
    }
}

pub fn screenshot_masked<R: Runtime>(
    win: &Page<R>,
    hide_js: &str,
    restore_js: &str,
) -> Result<(Vec<u8>, u64), String> {
    let (tx, rx) = channel::<Result<(Vec<u8>, u64), String>>();
    let (hide, restore) = (hide_js.to_string(), restore_js.to_string());
    win.with_webview(move |pv| unsafe {
        let chain = Box::into_raw(Box::new(Chain {
            tx,
            wk: pv.inner(),
            restore,
            masked: Ok(0),
            png: None,
        }));
        chain_eval(chain, &hide, chain_hidden);
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(30))
        .map_err(|_| "screenshot timed out".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scripted_readback(
        target: Option<(f64, f64)>,
        samples: &[Result<&str, &str>],
    ) -> (Result<(f64, f64), String>, Duration, Vec<Duration>) {
        let clock = Cell::new(Duration::ZERO);
        let mut samples_iter = samples.iter();
        let mut timeouts = Vec::new();
        let result = poll_css_viewport(
            target,
            |timeout| {
                timeouts.push(timeout);
                let sample = samples_iter
                    .next()
                    .unwrap_or_else(|| samples.last().unwrap());
                match sample {
                    Ok(s) => parse_css_viewport(s),
                    Err(e) => {
                        if *e == "eval timed out" {
                            clock.set(clock.get() + timeout);
                        }
                        Err(e.to_string())
                    }
                }
            },
            || clock.get(),
            |delay| clock.set(clock.get() + delay),
        );
        (result, clock.get(), timeouts)
    }

    #[test]
    fn css_readback_parses_real_dimensions_and_rejects_invalid_values() {
        assert_eq!(
            parse_css_viewport(" 1440, 1000 ").unwrap(),
            (1440.0, 1000.0)
        );
        assert_eq!(parse_css_viewport("0,0").unwrap(), (0.0, 0.0));
        for s in [
            "", "1440", "1440,", "null", "NaN,1000", "1440,inf", "-1,1000",
        ] {
            assert!(parse_css_viewport(s).is_err(), "{s}");
        }
    }

    #[test]
    fn css_readback_retries_empty_errors_and_stale_layout_until_target() {
        let samples = [
            Ok("0,0"),
            Ok(""),
            Err("javascript error"),
            Ok("900,640"),
            Ok("1440,0"),
            Ok("1440,1000"),
        ];
        let (result, elapsed, attempts) = scripted_readback(Some((1440.0, 1000.0)), &samples);
        assert_eq!(result.unwrap(), (1440.0, 1000.0));
        assert_eq!(attempts.len(), samples.len());
        assert_eq!(elapsed, Duration::from_millis(100));
    }

    #[test]
    fn css_initial_readback_waits_for_nonzero_dimensions() {
        let (result, _, attempts) = scripted_readback(None, &[Ok("0,0"), Ok("900,640")]);
        assert_eq!(result.unwrap(), (900.0, 640.0));
        assert_eq!(attempts.len(), 2);
    }

    #[test]
    fn css_readback_timeout_reports_measured_mismatch_and_empty_viewport() {
        for (sample, measured) in [("900,640", "measured 900x640"), ("0,0", "measured 0x0")] {
            let (result, elapsed, _) = scripted_readback(Some((1440.0, 1000.0)), &[Ok(sample)]);
            let error = result.unwrap_err();
            assert!(error.contains("requested 1440x1000"), "{error}");
            assert!(error.contains(measured), "{error}");
            assert_eq!(elapsed, VIEWPORT_TIMEOUT);
        }
    }

    #[test]
    fn css_missing_callbacks_share_deadline_instead_of_waiting_fifteen_seconds() {
        let (result, elapsed, timeouts) =
            scripted_readback(Some((1440.0, 1000.0)), &[Err("eval timed out")]);
        let error = result.unwrap_err();
        assert!(error.contains("no CSS viewport measurement"), "{error}");
        assert!(error.contains("eval timed out"), "{error}");
        assert_eq!(elapsed, VIEWPORT_TIMEOUT);
        assert_eq!(timeouts.len(), 8);
        assert_eq!(timeouts.last(), Some(&Duration::from_millis(110)));
    }

    #[test]
    fn css_failed_readback_preserves_last_measured_dimensions() {
        let (result, elapsed, _) = scripted_readback(
            Some((1440.0, 1000.0)),
            &[Ok("900,640"), Err("eval timed out")],
        );
        let error = result.unwrap_err();
        assert!(error.contains("measured 900x640"), "{error}");
        assert!(error.contains("eval timed out"), "{error}");
        assert_eq!(elapsed, VIEWPORT_TIMEOUT);
    }

    #[test]
    fn native_pointer_buttons_include_press_drag_and_release() {
        for (button, mask) in [(Button::Left, 1), (Button::Right, 2)] {
            assert_eq!(mouse_spec(Mouse::Down, button).3, mask);
            assert_eq!(mouse_spec(Mouse::Drag, button).3, mask);
            assert_eq!(mouse_spec(Mouse::Up, button).3, 0);
            assert_eq!(mouse_spec(Mouse::Move, button).3, 0);
        }
    }

    #[test]
    fn pointer_state_is_nested_and_thread_local() {
        // Exercise scope restoration without installing AppKit hooks in the test runner.
        assert_eq!(POINTER_BUTTONS.with(Cell::get), None);
        let view = 1usize as Id;
        let outer = PointerButtons(
            POINTER_BUTTONS.with(|s| s.replace(Some(1))),
            POINTER_VIEW.with(|s| s.replace(view)),
        );
        let inner = PointerButtons(
            POINTER_BUTTONS.with(|s| s.replace(Some(0))),
            POINTER_VIEW.with(|s| s.replace(std::ptr::null_mut())),
        );
        assert_eq!(POINTER_BUTTONS.with(Cell::get), Some(0));
        drop(inner);
        assert_eq!(POINTER_BUTTONS.with(Cell::get), Some(1));
        assert_eq!(POINTER_VIEW.with(Cell::get), view);
        std::thread::spawn(|| {
            assert_eq!(POINTER_BUTTONS.with(Cell::get), None);
            assert!(POINTER_VIEW.with(Cell::get).is_null());
        })
        .join()
        .unwrap();
        drop(outer);
        assert_eq!(POINTER_BUTTONS.with(Cell::get), None);
        assert!(POINTER_VIEW.with(Cell::get).is_null());
    }
}
