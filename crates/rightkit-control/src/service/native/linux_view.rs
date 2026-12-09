use crate::service::input::{Button, KeyEv, Mouse, MouseEv};
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use rightkit_automation::keys::appkit;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};
use tauri::{Runtime, WebviewWindow};
use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebView, WebViewExt};

const CSS_VIEWPORT: &str = "innerWidth + ',' + innerHeight";
const VIEWPORT_TIMEOUT: Duration = Duration::from_secs(2);
const PENDING: &str = "__rk_control_pending__";
const LOST: &str = "__rk_control_lost__";

static ASYNC_SEQ: AtomicU64 = AtomicU64::new(0);

static HIDDEN_MAPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const OFF_SCREEN: i32 = -32_000;

/// WebKit lays out, paints and takes input only in a mapped view. A hidden window (the run's
/// `hidden=1`, which the app honours by never showing it) is mapped where no one sees it: at
/// `OFF_SCREEN` on both axes, fully transparent, out of the taskbar and pager, refusing focus from
/// the window manager, never raised. It is the Linux form of the Mac's ordered-out window.
fn lay_out_hidden(view: &WebView) {
    if view.is_mapped() {
        if let Some(window) = view
            .toplevel()
            .and_then(|t| t.downcast::<gtk::Window>().ok())
        {
            if HIDDEN_MAPPED.load(Ordering::Relaxed) {
                give_hidden_focus(&window);
            }
        }
        return;
    }
    let Some(window) = view
        .toplevel()
        .and_then(|t| t.downcast::<gtk::Window>().ok())
    else {
        return;
    };
    let hidden_run = crate::service::session::current().is_some_and(|s| s.hidden);
    if window.is_visible() || !hidden_run {
        return;
    }
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.set_accept_focus(false);
    window.set_focus_on_map(false);
    window.set_keep_below(true);
    window.set_opacity(0.0);
    window.move_(OFF_SCREEN, OFF_SCREEN);
    window.show_all();
    window.move_(OFF_SCREEN, OFF_SCREEN);
    HIDDEN_MAPPED.store(true, Ordering::Relaxed);
    while gtk::events_pending() && !view.is_mapped() {
        gtk::main_iteration_do(false);
    }
    give_hidden_focus(&window);
}

/// WebKit takes input only into a window that has toplevel focus. A hidden window never gets it
/// from the window manager, so it is told it has it, as the toolkit's own focus-in would; nothing
/// is raised, shown or taken from another window.
fn give_hidden_focus(window: &gtk::Window) {
    if window.has_toplevel_focus() {
        return;
    }
    let Some(gdk_window) = window.window() else {
        return;
    };
    let device = window
        .display()
        .default_seat()
        .and_then(|seat| seat.keyboard());
    unsafe {
        let ev = new_event(gdk_sys::GDK_FOCUS_CHANGE, &gdk_window, device.as_ref());
        let f = ev.0 as *mut gdk_sys::GdkEventFocus;
        (*f).in_ = 1;
        gtk_sys::gtk_widget_event(window.upcast_ref::<gtk::Widget>().to_glib_none().0, ev.0);
    }
}

fn on_view<R: Runtime, T: Send + 'static>(
    win: &WebviewWindow<R>,
    f: impl FnOnce(&WebView) -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = channel();
    win.with_webview(move |pv| {
        let view = pv.inner();
        lay_out_hidden(&view);
        let _ = tx.send(f(&view));
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| "webview call timed out".to_string())
}

type JsReply = Sender<Result<String, String>>;

/// Runs `js` through `webkit_web_view_run_javascript`, which every WebKitGTK 2.x has, and sends
/// its result as text: a string result as itself, any other value as empty, an exception as the
/// error. The C call is used directly so the same code builds whether or not the 2.40 binding,
/// which marks the call deprecated, is enabled in the graph.
fn run_js(view: &WebView, js: &str, tx: JsReply) {
    unsafe extern "C" fn done(
        source: *mut gtk::glib::gobject_ffi::GObject,
        result: *mut gtk::gio::ffi::GAsyncResult,
        data: gtk::glib::ffi::gpointer,
    ) {
        let tx = Box::from_raw(data as *mut JsReply);
        let mut error = std::ptr::null_mut();
        let reply = webkit2gtk_sys::webkit_web_view_run_javascript_finish(
            source as *mut webkit2gtk_sys::WebKitWebView,
            result,
            &mut error,
        );
        let out = if reply.is_null() {
            let message = if error.is_null() {
                "javascript error".to_string()
            } else {
                let text = std::ffi::CStr::from_ptr((*error).message)
                    .to_string_lossy()
                    .into_owned();
                gtk::glib::ffi::g_error_free(error);
                text
            };
            Err(message)
        } else {
            let value = webkit2gtk_sys::webkit_javascript_result_get_js_value(reply);
            let text = if !value.is_null() && javascriptcore_rs_sys::jsc_value_is_string(value) != 0
            {
                let raw = javascriptcore_rs_sys::jsc_value_to_string(value);
                let text = std::ffi::CStr::from_ptr(raw).to_string_lossy().into_owned();
                gtk::glib::ffi::g_free(raw.cast());
                text
            } else {
                String::new()
            };
            webkit2gtk_sys::webkit_javascript_result_unref(reply);
            Ok(text)
        };
        let _ = tx.send(out);
    }
    let script = std::ffi::CString::new(js.replace('\0', "")).unwrap_or_default();
    let data = Box::into_raw(Box::new(tx)) as gtk::glib::ffi::gpointer;
    unsafe {
        webkit2gtk_sys::webkit_web_view_run_javascript(
            view.to_glib_none().0,
            script.as_ptr(),
            std::ptr::null_mut(),
            Some(done),
            data,
        );
    }
}

pub fn eval<R: Runtime>(win: &WebviewWindow<R>, js: &str) -> Result<String, String> {
    eval_with_timeout(win, js, Duration::from_secs(15))
}

fn eval_with_timeout<R: Runtime>(
    win: &WebviewWindow<R>,
    js: &str,
    timeout: Duration,
) -> Result<String, String> {
    let (tx, rx) = channel();
    let js = js.to_string();
    win.with_webview(move |pv| {
        let view = pv.inner();
        lay_out_hidden(&view);
        run_js(&view, &js, tx)
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(timeout)
        .map_err(|_| "eval timed out".to_string())?
}

/// Runs `expr`, which may be a promise, to its settled value. WebKitGTK before 2.40 has no
/// awaiting call, so the settled value is parked under a one-use key and read back.
pub fn wait_slice<R: Runtime>(
    win: &WebviewWindow<R>,
    expr: &str,
    timeout: Duration,
) -> Result<String, String> {
    let key = format!(
        "__rkControlSlice{}_{}",
        std::process::id(),
        ASYNC_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let start = format!(
        "(function(){{var k={k:?};Object.defineProperty(window,k,{{value:{{d:false}},configurable:true,writable:true,enumerable:false}});\
         Promise.resolve().then(function(){{return ({expr});}}).then(\
         function(v){{window[k]={{d:true,v:(typeof v==='string'?v:JSON.stringify(v))}};}},\
         function(e){{window[k]={{d:true,e:String((e&&e.message)||e)}};}});return '';}})()",
        k = key
    );
    let poll = format!(
        "(function(){{var k={k:?};if(!(k in window))return {LOST:?};var s=window[k];if(!s.d)return {PENDING:?};delete window[k];return JSON.stringify(s);}})()",
        k = key
    );
    let deadline = Instant::now() + timeout;
    eval_with_timeout(win, &start, timeout)?;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            let _ = eval_with_timeout(
                win,
                &format!("delete window[{key:?}]"),
                Duration::from_secs(1),
            );
            return Err("wait slice timed out".into());
        }
        let raw = eval_with_timeout(win, &poll, left)?;
        if raw == LOST {
            return Err("the page was replaced while the wait ran".into());
        }
        if raw != PENDING {
            let settled: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| format!("wait slice reply: {e}"))?;
            if let Some(e) = settled.get("e").and_then(|v| v.as_str()) {
                return Err(e.to_string());
            }
            return Ok(settled
                .get("v")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string());
        }
        std::thread::sleep(Duration::from_millis(10).min(left));
    }
}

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

fn css_viewport<R: Runtime>(win: &WebviewWindow<R>) -> Option<(f64, f64)> {
    parse_css_viewport(&eval(win, CSS_VIEWPORT).ok()?).ok()
}

pub fn read_viewport<R: Runtime>(
    win: &WebviewWindow<R>,
    timeout: Duration,
) -> Result<(f64, f64), String> {
    parse_css_viewport(&eval_with_timeout(win, CSS_VIEWPORT, timeout)?)
}

/// A hidden window has no window manager fitting it to a screen, so the size asked for must be met
/// exactly, as on the Mac.
pub fn requires_exact_size<R: Runtime>(win: &WebviewWindow<R>) -> Result<bool, String> {
    on_view(win, |view| {
        !view.is_mapped() || HIDDEN_MAPPED.load(Ordering::Relaxed)
    })
}

pub fn apply_viewport<R: Runtime>(
    win: &WebviewWindow<R>,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let start = Instant::now();
    let viewport = loop {
        match read_viewport(win, Duration::from_millis(250)) {
            Ok(size) if size.0 > 0.0 && size.1 > 0.0 => break size,
            _ if start.elapsed() >= VIEWPORT_TIMEOUT => {
                return Err("CSS viewport readback timed out before resize".into())
            }
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    on_view(win, move |view| {
        let alloc = view.allocation();
        let scale = f64::from(alloc.width()) / viewport.0;
        if !scale.is_finite() || scale <= 0.0 {
            return Err("invalid native webview bounds for viewport resize".to_string());
        }
        let window = view
            .toplevel()
            .and_then(|t| t.downcast::<gtk::Window>().ok())
            .ok_or("webview has no window")?;
        let (w, h) = window.size();
        let dw = ((f64::from(width) - viewport.0) * scale).round() as i32;
        let dh = ((f64::from(height) - viewport.1) * scale).round() as i32;
        let (nw, nh) = (w + dw, h + dh);
        if nw <= 0 || nh <= 0 {
            return Err("invalid native webview bounds for viewport resize".to_string());
        }
        window.set_size_request(-1, -1);
        window.resize(nw, nh);
        Ok(())
    })?
}

pub fn focus_window<R: Runtime>(win: &WebviewWindow<R>) -> Result<String, String> {
    on_view(win, |view| {
        view.grab_focus();
        if !view.has_focus() && view.is_mapped() {
            return Err("webview did not take focus".to_string());
        }
        Ok("webview focused (no window raised, no window shown)".to_string())
    })?
}

fn gdk_state(flags: u64) -> gdk_sys::GdkModifierType {
    let mut state = 0;
    if flags & appkit::FLAG_SHIFT != 0 {
        state |= gdk_sys::GDK_SHIFT_MASK;
    }
    if flags & appkit::FLAG_CTRL != 0 {
        state |= gdk_sys::GDK_CONTROL_MASK;
    }
    if flags & appkit::FLAG_ALT != 0 {
        state |= gdk_sys::GDK_MOD1_MASK;
    }
    if flags & appkit::FLAG_CMD != 0 {
        state |= gdk_sys::GDK_META_MASK | gdk_sys::GDK_SUPER_MASK;
    }
    state
}

/// The widget's own event window and the offset of the widget inside it.
fn event_window(view: &WebView) -> Result<(gtk::gdk::Window, f64, f64), String> {
    let window = view.window().ok_or("webview is not realized")?;
    if view.has_window() {
        return Ok((window, 0.0, 0.0));
    }
    let a = view.allocation();
    Ok((window, f64::from(a.x()), f64::from(a.y())))
}

fn event_time() -> u32 {
    gtk::current_event_time().max(1)
}

struct RawEvent(*mut gdk_sys::GdkEvent);
impl Drop for RawEvent {
    fn drop(&mut self) {
        unsafe { gdk_sys::gdk_event_free(self.0) };
    }
}

unsafe fn new_event(
    ty: gdk_sys::GdkEventType,
    window: &gtk::gdk::Window,
    device: Option<&gtk::gdk::Device>,
) -> RawEvent {
    let ev = gdk_sys::gdk_event_new(ty);
    let any = ev as *mut gdk_sys::GdkEventAny;
    let w: *mut gdk_sys::GdkWindow = window.to_glib_full();
    (*any).window = w;
    (*any).send_event = 1;
    if let Some(d) = device {
        gdk_sys::gdk_event_set_device(ev, d.to_glib_none().0);
    }
    RawEvent(ev)
}

fn send(view: &WebView, ev: &RawEvent) {
    unsafe {
        gtk_sys::gtk_widget_event(view.upcast_ref::<gtk::Widget>().to_glib_none().0, ev.0);
    }
}

fn pointer_device(view: &WebView) -> Option<gtk::gdk::Device> {
    view.display().default_seat()?.pointer()
}

fn keyboard_device(view: &WebView) -> Option<gtk::gdk::Device> {
    view.display().default_seat()?.keyboard()
}

fn page_point(view: &WebView, viewport: Option<(f64, f64)>, x: f64, y: f64) -> (f64, f64) {
    let a = view.allocation();
    let scale = match viewport {
        Some((w, _)) if w > 0.0 => f64::from(a.width()) / w,
        _ => 1.0,
    };
    (x * scale, y * scale)
}

fn button_number(b: Button) -> u32 {
    match b {
        Button::Left => 1,
        Button::Right => 3,
    }
}

fn button_mask(b: Button) -> gdk_sys::GdkModifierType {
    match b {
        Button::Left => gdk_sys::GDK_BUTTON1_MASK,
        Button::Right => gdk_sys::GDK_BUTTON3_MASK,
    }
}

fn dispatch_mouse(view: &WebView, viewport: Option<(f64, f64)>, e: &MouseEv) -> Result<(), String> {
    let (window, ox, oy) = event_window(view)?;
    let (px, py) = page_point(view, viewport, e.x, e.y);
    let (x, y) = (px + ox, py + oy);
    let (rx, ry) = window.root_coords(x.round() as i32, y.round() as i32);
    let device = pointer_device(view);
    let state = gdk_state(e.flags);
    let time = event_time();
    unsafe {
        match e.kind {
            Mouse::Move | Mouse::Drag => {
                let ev = new_event(gdk_sys::GDK_MOTION_NOTIFY, &window, device.as_ref());
                let m = ev.0 as *mut gdk_sys::GdkEventMotion;
                (*m).time = time;
                (*m).x = x;
                (*m).y = y;
                (*m).x_root = f64::from(rx);
                (*m).y_root = f64::from(ry);
                (*m).state = state
                    | if e.kind == Mouse::Drag {
                        button_mask(e.button)
                    } else {
                        0
                    };
                send(view, &ev);
            }
            Mouse::Down | Mouse::Up => {
                let press = e.kind == Mouse::Down;
                let mut types = vec![if press {
                    gdk_sys::GDK_BUTTON_PRESS
                } else {
                    gdk_sys::GDK_BUTTON_RELEASE
                }];
                if press && e.clicks == 2 {
                    types.push(gdk_sys::GDK_DOUBLE_BUTTON_PRESS);
                } else if press && e.clicks >= 3 {
                    types.push(gdk_sys::GDK_TRIPLE_BUTTON_PRESS);
                }
                for ty in types {
                    let ev = new_event(ty, &window, device.as_ref());
                    let b = ev.0 as *mut gdk_sys::GdkEventButton;
                    (*b).time = time;
                    (*b).x = x;
                    (*b).y = y;
                    (*b).x_root = f64::from(rx);
                    (*b).y_root = f64::from(ry);
                    (*b).button = button_number(e.button);
                    (*b).state = state | if press { 0 } else { button_mask(e.button) };
                    send(view, &ev);
                }
            }
        }
    }
    Ok(())
}

pub fn mouse<R: Runtime>(
    win: &WebviewWindow<R>,
    kind: Mouse,
    button: Button,
    x: f64,
    y: f64,
    clicks: i64,
    flags: u64,
) -> Result<(), String> {
    mouse_batch(
        win,
        &[MouseEv {
            kind,
            button,
            x,
            y,
            clicks,
            flags,
        }],
    )
}

pub fn mouse_batch<R: Runtime>(win: &WebviewWindow<R>, evs: &[MouseEv]) -> Result<(), String> {
    let viewport = css_viewport(win);
    let evs = evs.to_vec();
    on_view(win, move |view| {
        for e in &evs {
            dispatch_mouse(view, viewport, e)?;
        }
        Ok(())
    })?
}

pub fn wheel<R: Runtime>(
    win: &WebviewWindow<R>,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
) -> Result<(), String> {
    let viewport = css_viewport(win);
    on_view(win, move |view| {
        let (window, ox, oy) = event_window(view)?;
        let (px, py) = page_point(view, viewport, x, y);
        let (ex, ey) = (px + ox, py + oy);
        let (rx, ry) = window.root_coords(ex.round() as i32, ey.round() as i32);
        let device = pointer_device(view);
        unsafe {
            let ev = new_event(gdk_sys::GDK_SCROLL, &window, device.as_ref());
            let s = ev.0 as *mut gdk_sys::GdkEventScroll;
            (*s).time = event_time();
            (*s).x = ex;
            (*s).y = ey;
            (*s).x_root = f64::from(rx);
            (*s).y_root = f64::from(ry);
            (*s).direction = gdk_sys::GDK_SCROLL_SMOOTH;
            // GTK scrolls one smooth unit as one line step; the order's deltas are CSS pixels.
            (*s).delta_x = dx / 40.0;
            (*s).delta_y = dy / 40.0;
            send(view, &ev);
        }
        Ok(())
    })?
}

/// The GDK key value for an AppKit key code and the characters it carries.
fn keyval(code: u16, chars: &str) -> u32 {
    let named = match code {
        0x24 => 0xff0d,
        0x30 => 0xff09,
        0x31 => 0x20,
        0x33 => 0xff08,
        0x35 => 0xff1b,
        0x75 => 0xffff,
        0x7B => 0xff51,
        0x7E => 0xff52,
        0x7C => 0xff53,
        0x7D => 0xff54,
        0x73 => 0xff50,
        0x77 => 0xff57,
        0x74 => 0xff55,
        0x79 => 0xff56,
        0x7A => 0xffbe,
        0x78 => 0xffbf,
        0x63 => 0xffc0,
        0x76 => 0xffc1,
        0x60 => 0xffc2,
        0x61 => 0xffc3,
        0x62 => 0xffc4,
        0x64 => 0xffc5,
        0x65 => 0xffc6,
        0x6D => 0xffc7,
        0x67 => 0xffc8,
        0x6F => 0xffc9,
        _ => 0,
    };
    if named != 0 {
        return named;
    }
    let c = chars
        .chars()
        .next()
        .filter(|c| !c.is_control())
        .or_else(|| appkit::ansi_char(code));
    match c {
        Some(c) => unsafe { gdk_sys::gdk_unicode_to_keyval(c as u32) },
        None => 0,
    }
}

fn hardware_keycode(keyval: u32) -> u16 {
    let Some(display) = gtk::gdk::Display::default() else {
        return 0;
    };
    let Some(keymap) = gtk::gdk::Keymap::for_display(&display) else {
        return 0;
    };
    keymap
        .entries_for_keyval(keyval)
        .first()
        .map(|k| k.keycode() as u16)
        .unwrap_or(0)
}

fn dispatch_key(
    view: &WebView,
    down: bool,
    code: u16,
    chars: &str,
    flags: u64,
) -> Result<(), String> {
    let kv = keyval(code, chars);
    if kv == 0 {
        return Err(format!("no key for code {code:#x} ({chars:?})"));
    }
    let window = view.window().ok_or("webview is not realized")?;
    let device = keyboard_device(view);
    let hw = hardware_keycode(kv);
    unsafe {
        let ev = new_event(
            if down {
                gdk_sys::GDK_KEY_PRESS
            } else {
                gdk_sys::GDK_KEY_RELEASE
            },
            &window,
            device.as_ref(),
        );
        let k = ev.0 as *mut gdk_sys::GdkEventKey;
        (*k).time = event_time();
        (*k).state = gdk_state(flags);
        (*k).keyval = kv;
        (*k).hardware_keycode = hw;
        (*k).is_modifier = 0;
        send(view, &ev);
    }
    Ok(())
}

pub fn keys<R: Runtime>(win: &WebviewWindow<R>, evs: &[KeyEv]) -> Result<(), String> {
    let evs = evs.to_vec();
    on_view(win, move |view| {
        for e in &evs {
            let KeyEv::Key {
                down,
                code,
                chars,
                flags,
            } = e;
            dispatch_key(view, *down, *code, chars, *flags)?;
        }
        Ok(())
    })?
}

fn snapshot_png(view: &WebView, tx: Sender<Result<Vec<u8>, String>>) {
    view.snapshot(
        SnapshotRegion::Visible,
        SnapshotOptions::NONE,
        None::<&gtk::gio::Cancellable>,
        move |result| {
            let out = result.map_err(|e| e.to_string()).and_then(|surface| {
                let image = cairo::ImageSurface::try_from(surface)
                    .map_err(|_| "snapshot is not an image surface".to_string())?;
                let mut png = Vec::new();
                image
                    .write_to_png(&mut png)
                    .map_err(|e| format!("png encode failed: {e}"))?;
                Ok(png)
            });
            let _ = tx.send(out);
        },
    );
}

pub fn screenshot_masked<R: Runtime>(
    win: &WebviewWindow<R>,
    hide_js: &str,
    restore_js: &str,
) -> Result<(Vec<u8>, u64), String> {
    let masked = eval(win, hide_js).and_then(|s| {
        s.trim()
            .trim_matches('"')
            .parse::<u64>()
            .map_err(|_| format!("masking script returned {s:?}"))
    });
    let masked = match masked {
        Ok(n) => n,
        Err(e) => {
            let _ = eval(win, restore_js);
            return Err(format!("screenshot masking failed ({e}); capture refused"));
        }
    };
    let (tx, rx) = channel();
    let sent = win
        .with_webview(move |pv| {
            let view = pv.inner();
            lay_out_hidden(&view);
            snapshot_png(&view, tx)
        })
        .map_err(|e| e.to_string());
    let png = sent.and_then(|_| {
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "screenshot timed out".to_string())?
    });
    let restored = eval(win, restore_js);
    match (png, restored) {
        (_, Err(e)) => Err(format!("could not restore masked elements: {e}")),
        (Err(e), _) => Err(e),
        (Ok(png), Ok(_)) => Ok((png, masked)),
    }
}
