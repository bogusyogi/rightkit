//! UI Automation: element reads, semantic actions, text proof reads. UIA is
//! initialized in the multithreaded apartment, so interface pointers may be used
//! from any thread that has called `ensure_com`.

use crate::model::*;
use crate::proof::{FieldText, TextSource, MAX_PROOF_BYTES};
use crate::uia_text::{
    classify_read, editable_decision, get_text_request_len, is_terminal_edit_name, truncate_utf16,
    unproven_document, FocusedFieldText, RowPush, TerminalLimits, TerminalRowCollector,
    TerminalRows, TextRead,
};
use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::time::Instant;
#[cfg(feature = "desktop-context")]
use std::{cell::RefCell, marker::PhantomData, rc::Rc};
use windows::core::{IUnknown, Interface, BSTR};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow, GA_ROOT};

/// A UIA read failed, which says nothing about the element.
#[cfg(feature = "desktop-context")]
#[derive(Debug)]
pub struct ReadFailed;

struct Shared<T>(T);
// SAFETY: UIA objects are created in the MTA and are free-threaded.
unsafe impl<T> Send for Shared<T> {}
unsafe impl<T> Sync for Shared<T> {}

thread_local! {
    static COM_READY: Cell<bool> = const { Cell::new(false) };
    #[cfg(feature = "desktop-context")]
    static PRIVATE_AUTO: RefCell<Option<IUIAutomation>> = const { RefCell::new(None) };
}

/// Join the multithreaded apartment on this thread (idempotent).
pub fn ensure_com() {
    COM_READY.with(|c| {
        if !c.get() {
            // S_FALSE / RPC_E_CHANGED_MODE are fine: COM is usable either way.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            c.set(true);
        }
    });
}

/// A worker's private UIA instance. Replacements create their own instance
/// without waiting for another worker's `CoCreateInstance` or provider calls.
#[cfg(feature = "desktop-context")]
pub struct PrivateAutomation(PhantomData<Rc<()>>);

#[cfg(feature = "desktop-context")]
impl PrivateAutomation {
    pub fn enter() -> Option<Self> {
        if PRIVATE_AUTO.with(|slot| slot.borrow().is_some()) {
            return None;
        }
        ensure_com();
        let instance = create_automation()?;
        PRIVATE_AUTO.with(|slot| *slot.borrow_mut() = Some(instance));
        Some(Self(PhantomData))
    }
}

#[cfg(feature = "desktop-context")]
impl Drop for PrivateAutomation {
    fn drop(&mut self) {
        drop(PRIVATE_AUTO.with(|slot| slot.take()));
    }
}

fn create_automation() -> Option<IUIAutomation> {
    unsafe {
        CoCreateInstance::<Option<&IUnknown>, IUIAutomation>(
            &CUIAutomation8,
            None,
            CLSCTX_INPROC_SERVER,
        )
        .or_else(|_| {
            CoCreateInstance::<Option<&IUnknown>, IUIAutomation>(
                &CUIAutomation,
                None,
                CLSCTX_INPROC_SERVER,
            )
        })
        .ok()
    }
}

fn automation() -> Option<IUIAutomation> {
    static AUTO: OnceLock<Option<Shared<IUIAutomation>>> = OnceLock::new();
    ensure_com();
    #[cfg(feature = "desktop-context")]
    if let Some(instance) = PRIVATE_AUTO.with(|slot| slot.borrow().clone()) {
        return Some(instance);
    }
    AUTO.get_or_init(|| create_automation().map(Shared))
        .as_ref()
        .map(|s| s.0.clone())
}

/// Set provider timeouts on the calling worker's private UIA instance.
#[cfg(feature = "desktop-context")]
pub fn set_provider_timeouts(connection_ms: u32, transaction_ms: u32) -> bool {
    let Some(auto) = PRIVATE_AUTO.with(|slot| slot.borrow().clone()) else {
        return false;
    };
    let Ok(auto2) = auto.cast::<IUIAutomation2>() else {
        return false;
    };
    // SAFETY: plain property setters on a free-threaded instance.
    unsafe {
        let mut ok = true;
        if connection_ms != 0 {
            ok &= auto2.SetConnectionTimeout(connection_ms).is_ok();
        }
        if transaction_ms != 0 {
            ok &= auto2.SetTransactionTimeout(transaction_ms).is_ok();
        }
        ok
    }
}

/// An opaque UI Automation element. The native interface pointer is private to the crate, so no
/// `windows` crate type appears in the public surface; keep and move an `El` between threads
/// (it is `Send + Sync`) and use the methods here to read it.
#[derive(Clone)]
pub struct El(pub(crate) IUIAutomationElement);
// SAFETY: see `Shared`.
unsafe impl Send for El {}
unsafe impl Sync for El {}

fn win_err(e: windows::core::Error, op: &'static str) -> Error {
    let code = e.code().0;
    match code as u32 {
        // UIA_E_NOTSUPPORTED, UIA_E_INVALIDOPERATION, E_NOTIMPL
        0x8004_0201 | 0x8013_1509 | 0x8000_4001 => Error::Unsupported(op),
        // UIA_E_ELEMENTNOTAVAILABLE, UIA_E_ELEMENTNOTENABLED
        0x8004_0200 | 0x8004_0206 => Error::NotFound(format!("element unavailable during {op}")),
        // E_ACCESSDENIED: UIPI, the target is elevated and we are not
        0x8007_0005 => Error::PermissionDenied("target is elevated (UIPI)"),
        _ => Error::Platform(i64::from(code), op),
    }
}

pub fn element_from_hwnd(hwnd: isize) -> Result<El> {
    let a = automation().ok_or(Error::Unsupported("UI Automation unavailable"))?;
    unsafe { a.ElementFromHandle(HWND(hwnd as *mut _)) }
        .map(El)
        .map_err(|e| win_err(e, "ElementFromHandle"))
}

fn control_name(id: i32) -> &'static str {
    const NAMES: [&str; 41] = [
        "Button",
        "Calendar",
        "CheckBox",
        "ComboBox",
        "Edit",
        "Hyperlink",
        "Image",
        "ListItem",
        "List",
        "Menu",
        "MenuBar",
        "MenuItem",
        "ProgressBar",
        "RadioButton",
        "ScrollBar",
        "Slider",
        "Spinner",
        "StatusBar",
        "Tab",
        "TabItem",
        "Text",
        "ToolBar",
        "ToolTip",
        "Tree",
        "TreeItem",
        "Custom",
        "Group",
        "Thumb",
        "DataGrid",
        "DataItem",
        "Document",
        "SplitButton",
        "Window",
        "Pane",
        "Header",
        "HeaderItem",
        "Table",
        "TitleBar",
        "Separator",
        "SemanticZoom",
        "AppBar",
    ];
    NAMES
        .get((id - 50000) as usize)
        .copied()
        .unwrap_or("Unknown")
}

fn normalize_role(native: &str) -> &'static str {
    match native {
        "Button" | "SplitButton" => "button",
        "Edit" | "ComboBox" => "textfield",
        "Document" => "textarea",
        "Text" => "text",
        "Window" => "window",
        "CheckBox" => "checkbox",
        "RadioButton" => "radio",
        "MenuItem" => "menuitem",
        "Menu" | "MenuBar" => "menu",
        "Group" | "Pane" | "Custom" => "group",
        "Image" => "image",
        "List" | "Tree" | "Table" | "DataGrid" => "list",
        "ListItem" | "TreeItem" | "DataItem" => "row",
        "ToolBar" => "toolbar",
        "Slider" => "slider",
        "Tab" => "tabs",
        "Hyperlink" => "link",
        _ => "other",
    }
}

fn b(v: windows::core::Result<windows::core::BOOL>) -> Option<bool> {
    v.ok().map(|x| x.as_bool())
}
fn s(v: windows::core::Result<BSTR>) -> Option<String> {
    v.ok().map(|x| x.to_string()).filter(|x| !x.is_empty())
}

impl El {
    fn pattern<T: Interface>(&self, id: UIA_PATTERN_ID) -> Option<T> {
        unsafe { self.0.GetCurrentPatternAs::<T>(id) }.ok()
    }
    /// `IsPassword`, or `None` when UIA cannot read it (unlike `is_password`, which hides that).
    pub fn password_state(&self) -> Option<bool> {
        b(unsafe { self.0.CurrentIsPassword() })
    }
    pub fn is_password(&self) -> bool {
        is_secure(self.password_state())
    }
    pub fn pid(&self) -> Option<i32> {
        unsafe { self.0.CurrentProcessId() }.ok()
    }
    pub fn rect(&self) -> Option<Rect> {
        let r: RECT = unsafe { self.0.CurrentBoundingRectangle() }.ok()?;
        (r.right > r.left && r.bottom > r.top).then(|| Rect {
            x: f64::from(r.left),
            y: f64::from(r.top),
            w: f64::from(r.right - r.left),
            h: f64::from(r.bottom - r.top),
        })
    }
    pub fn children(&self) -> Vec<El> {
        let Some(a) = automation() else { return vec![] };
        unsafe {
            let Ok(cond) = a.ControlViewCondition() else {
                return vec![];
            };
            let Ok(arr) = self.0.FindAll(TreeScope_Children, &cond) else {
                return vec![];
            };
            let n = arr.Length().unwrap_or(0);
            (0..n)
                .filter_map(|i| arr.GetElement(i).ok())
                .map(El)
                .collect()
        }
    }
    /// Tri-state `children`: `Err(())` when the children cannot be listed (no automation
    /// instance, a provider failure, or an element that cannot be fetched), which `children`
    /// reports as an empty list and so cannot tell from a leaf. `Ok(vec![])` is a leaf.
    pub(crate) fn children_checked(&self) -> std::result::Result<Vec<El>, ()> {
        let a = automation().ok_or(())?;
        unsafe {
            let cond = a.ControlViewCondition().map_err(|_| ())?;
            let arr = match self.0.FindAll(TreeScope_Children, &cond) {
                Ok(arr) => arr,
                // The empty interface result the `windows` crate reports for a NULL out pointer
                // with a success code: nothing matched. A failure code is not that.
                Err(e) if e.code().is_ok() => return Ok(vec![]),
                Err(_) => return Err(()),
            };
            let n = arr.Length().map_err(|_| ())?;
            (0..n)
                .map(|i| arr.GetElement(i).map(El).map_err(|_| ()))
                .collect()
        }
    }
    /// Tri-state pattern fetch: `Ok(Some(p))` the element supports the pattern; `Ok(None)` UIA
    /// answered with no pattern (the element does not support it, which is not a failure);
    /// `Err(())` the call failed or the pattern could not be used, so support is unknown.
    /// `pattern` reports the last two the same way. The no-pattern classification is the one
    /// `parent_checked` uses for an empty interface result.
    pub(crate) fn pattern_checked<T: Interface>(
        &self,
        id: UIA_PATTERN_ID,
    ) -> std::result::Result<Option<T>, ()> {
        match unsafe { self.0.GetCurrentPatternAs::<T>(id) } {
            Ok(p) => Ok(Some(p)),
            Err(e) if e.code().is_ok() || e.code() == windows::Win32::Foundation::E_POINTER => {
                Ok(None)
            }
            Err(_) => Err(()),
        }
    }
    pub fn parent(&self) -> Option<El> {
        let a = automation()?;
        unsafe { a.ControlViewWalker().ok()?.GetParentElement(&self.0).ok() }.map(El)
    }
    pub fn has_focus(&self) -> bool {
        b(unsafe { self.0.CurrentHasKeyboardFocus() }).unwrap_or(false)
    }
    pub fn native_hwnd(&self) -> Option<isize> {
        let h = unsafe { self.0.CurrentNativeWindowHandle() }.ok()?;
        (!h.0.is_null()).then_some(h.0 as isize)
    }
    /// Tri-state `native_hwnd`: `Ok(Some(h))` the element has window handle `h`;
    /// `Ok(None)` the read succeeded and the element has no HWND of its own (a
    /// virtual element); `Err(())` the `CurrentNativeWindowHandle` call FAILED
    /// (element gone, provider error), which says nothing about whether it has
    /// one. `native_hwnd` reports the last two the same way; a caller that must
    /// not treat a failed read as "virtual" uses this.
    #[cfg(feature = "desktop-context")]
    pub fn native_hwnd_checked(&self) -> std::result::Result<Option<isize>, ReadFailed> {
        let h = unsafe { self.0.CurrentNativeWindowHandle() }.map_err(|_| ReadFailed)?;
        Ok((!h.0.is_null()).then_some(h.0 as isize))
    }
    /// Tri-state `parent`: `Ok(Some(p))` the parent element; `Ok(None)` the walker
    /// answered with no parent (the root of the ControlView tree); `Err(ReadFailed)` the
    /// automation instance, the walker or the call failed. The `Ok(None)` case is
    /// recognised by the empty interface result the `windows` crate reports for a
    /// NULL out pointer (`E_POINTER`, or a success code with no element); that
    /// classification is not verified against `windows` 0.62 on a real tree. A
    /// caller must therefore treat `Ok(None)` and `Err(ReadFailed)` both as "no proof of
    /// a parent", differing only in the diagnostic tag.
    #[cfg(feature = "desktop-context")]
    pub fn parent_checked(&self) -> std::result::Result<Option<El>, ReadFailed> {
        let a = automation().ok_or(ReadFailed)?;
        let walker = unsafe { a.ControlViewWalker() }.map_err(|_| ReadFailed)?;
        match unsafe { walker.GetParentElement(&self.0) } {
            Ok(p) => Ok(Some(El(p))),
            Err(e) if e.code().is_ok() || e.code() == windows::Win32::Foundation::E_POINTER => {
                Ok(None)
            }
            Err(_) => Err(ReadFailed),
        }
    }
    /// Top-level window handle that owns this element.
    pub fn top_hwnd(&self) -> Option<isize> {
        let mut cur = Some(self.clone());
        for _ in 0..64 {
            let e = cur?;
            if let Some(h) = e.native_hwnd() {
                let root = unsafe { GetAncestor(HWND(h as *mut _), GA_ROOT) };
                return Some(if root.0.is_null() { h } else { root.0 as isize });
            }
            cur = e.parent();
        }
        None
    }
    pub fn value_text(&self) -> Option<String> {
        let v: IUIAutomationValuePattern = self.pattern(UIA_ValuePatternId)?;
        unsafe { v.CurrentValue() }.ok().map(|x| x.to_string())
    }
}

/// Bounded, safety-first reads and guarded writes on an element. Every method here is
/// synchronous; wrap the call in [`super::bounded::with_deadline`] (or the `_within` helpers)
/// when the target may hang.
impl El {
    /// Whether the element is keyboard focusable, or `None` when UIA cannot say.
    pub fn is_keyboard_focusable(&self) -> Option<bool> {
        b(unsafe { self.0.CurrentIsKeyboardFocusable() })
    }

    /// The UIA runtime id (`UIA_RuntimeIdPropertyId`), which identifies this element for as long
    /// as it lives. `None` when the provider returns none or it cannot be read.
    pub fn runtime_id(&self) -> Option<Vec<i32>> {
        unsafe {
            let array = self.0.GetRuntimeId().ok()?;
            if array.is_null() {
                return None;
            }
            let result = (|| {
                if SafeArrayGetDim(array) != 1 {
                    return None;
                }
                let lower = SafeArrayGetLBound(array, 1).ok()?;
                let upper = SafeArrayGetUBound(array, 1).ok()?;
                if upper < lower {
                    return None;
                }
                let count = (upper - lower + 1) as usize;
                let mut data = std::ptr::null_mut();
                SafeArrayAccessData(array, &mut data).ok()?;
                let values = if data.is_null() {
                    None
                } else {
                    Some(std::slice::from_raw_parts(data as *const i32, count).to_vec())
                };
                let _ = SafeArrayUnaccessData(array);
                values
            })();
            let _ = SafeArrayDestroy(array);
            result
        }
    }

    /// First descendant whose native window handle is `hwnd` (a subtree search).
    pub fn find_descendant_by_native_window_handle(&self, hwnd: isize) -> Option<El> {
        let a = automation()?;
        unsafe {
            let cond = a
                .CreatePropertyCondition(
                    UIA_NativeWindowHandlePropertyId,
                    &variant_i32(hwnd as i32),
                )
                .ok()?;
            self.0.FindFirst(TreeScope_Descendants, &cond).ok().map(El)
        }
    }

    /// Whether this is an editable text target. An explicit `ValuePattern` read-only flag always
    /// makes it not editable. Otherwise it is editable when it is an Edit or Document control that
    /// is keyboard focusable (a control UIA cannot report as focusable counts as not focusable),
    /// or when it has a writable `ValuePattern` or a `TextEditPattern` (the last is what Chromium
    /// contenteditable composers expose). `None` when the control type or a present
    /// `ValuePattern`'s read-only flag cannot be read. A password field still counts as editable;
    /// check [`El::password_state`] separately.
    pub fn is_editable(&self) -> Option<bool> {
        let ct = unsafe { self.0.CurrentControlType() }.ok()?;
        let text_control = ct == UIA_EditControlTypeId || ct == UIA_DocumentControlTypeId;
        let keyboard_focusable = self.is_keyboard_focusable().unwrap_or(false);
        let value_read_only = match self.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            Some(v) => Some(b(unsafe { v.CurrentIsReadOnly() })?),
            None => None,
        };
        let has_text_edit = self
            .pattern::<IUIAutomationTextEditPattern>(UIA_TextEditPatternId)
            .is_some();
        Some(editable_decision(
            text_control,
            keyboard_focusable,
            value_read_only,
            has_text_edit,
        ))
    }

    /// Whether UI Automation reports a writable ValuePattern. This reads capability metadata only.
    #[cfg(feature = "desktop-context")]
    pub fn has_writable_value_pattern(&self) -> Option<bool> {
        let pattern = self.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId)?;
        b(unsafe { pattern.CurrentIsReadOnly() }).map(|read_only| !read_only)
    }

    /// Whether the `ValuePattern` value is empty. `None` when there is no `ValuePattern` or the
    /// read fails. Does not check for a password field.
    pub fn value_is_empty(&self) -> Option<bool> {
        let v = self.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId)?;
        unsafe { v.CurrentValue() }.ok().map(|x| x.is_empty())
    }

    /// `ValuePattern` text of at most `limit_utf16` UTF-16 units, keeping "no pattern or read
    /// failed" ([`TextRead::Absent`]) apart from "over the limit" ([`TextRead::TooLarge`]).
    /// Fails closed to `Absent` unless UIA positively reports the element is not a password field.
    pub fn read_value_checked(&self, limit_utf16: usize) -> TextRead {
        if self.password_state() != Some(false) {
            return TextRead::Absent;
        }
        let Some(v) = self.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId) else {
            return TextRead::Absent;
        };
        match unsafe { v.CurrentValue() } {
            Ok(text) => classify_read(text.len(), limit_utf16, || text.to_string()),
            Err(_) => TextRead::Absent,
        }
    }

    /// [`El::read_value_checked`] as an `Option`: `None` when absent or over the limit.
    pub fn read_value(&self, limit_utf16: usize) -> Option<String> {
        self.read_value_checked(limit_utf16).into_option()
    }

    /// `TextPattern` document text of at most `limit_utf16` UTF-16 units. The read asks UIA for
    /// one unit more than the limit so an oversized document is reported as
    /// [`TextRead::TooLarge`] and never copied. Same password rule as [`El::read_value_checked`].
    pub fn read_document_text_checked(&self, limit_utf16: usize) -> TextRead {
        if self.password_state() != Some(false) {
            return TextRead::Absent;
        }
        let Some(tp) = self.pattern::<IUIAutomationTextPattern>(UIA_TextPatternId) else {
            return TextRead::Absent;
        };
        let text = unsafe {
            tp.DocumentRange()
                .and_then(|r| r.GetText(get_text_request_len(limit_utf16)))
        };
        match text {
            Ok(text) => classify_read(text.len(), limit_utf16, || text.to_string()),
            Err(_) => TextRead::Absent,
        }
    }

    /// [`El::read_document_text_checked`] as an `Option`: `None` when absent or over the limit.
    pub fn read_document_text(&self, limit_utf16: usize) -> Option<String> {
        self.read_document_text_checked(limit_utf16).into_option()
    }

    /// Rows of VS Code's integrated terminal, which exposes its buffer only as `ListItem` rows
    /// when screen-reader mode is on (the focused edit itself returns a static label).
    ///
    /// `self` must be the focused `Edit` whose name starts with "Terminal", in process
    /// `expected_pid`, with `expected_window` (an `HWND` as `isize`) the foreground window. The
    /// rows are read only from the single `List` found under the element two control-view
    /// parents up, so an unrelated pane can never become the source. Returns `None` when any of
    /// that does not hold, when `deadline` passes, or when a [`TerminalLimits`] budget is
    /// exceeded. The result names the list's runtime id and native window handle so two reads can
    /// be compared for the same scope.
    pub fn terminal_rows(
        &self,
        expected_pid: i32,
        expected_window: isize,
        limits: &TerminalLimits,
        deadline: Instant,
    ) -> Option<TerminalRows> {
        let expired = || Instant::now() >= deadline;
        let foreground_is_expected =
            || unsafe { GetForegroundWindow() }.0 as isize == expected_window;
        let handle_of = |e: &El| -> Option<isize> {
            Some(unsafe { e.0.CurrentNativeWindowHandle() }.ok()?.0 as isize)
        };
        if expired() {
            return None;
        }
        if unsafe { self.0.CurrentControlType() }.ok()? != UIA_EditControlTypeId {
            return None;
        }
        let name = unsafe { self.0.CurrentName() }.ok()?.to_string();
        if !is_terminal_edit_name(&name) {
            return None;
        }
        if self.pid()? != expected_pid || !foreground_is_expected() {
            return None;
        }
        let a = automation()?;
        let walker = unsafe { a.ControlViewWalker() }.ok()?;
        let mut ancestor = self.0.clone();
        for _ in 0..2 {
            if expired() {
                return None;
            }
            ancestor = unsafe { walker.GetParentElement(&ancestor) }.ok()?;
        }
        let ancestor = El(ancestor);
        if ancestor.pid()? != expected_pid || !foreground_is_expected() {
            return None;
        }
        let ancestor_handle = handle_of(&ancestor)?;
        if ancestor_handle != 0 && ancestor_handle != expected_window {
            return None;
        }
        unsafe {
            let list_condition = a
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &variant_i32(UIA_ListControlTypeId.0),
                )
                .ok()?;
            let lists = ancestor
                .0
                .FindAll(TreeScope_Subtree, &list_condition)
                .ok()?;
            if expired() || lists.Length().ok()? != 1 {
                return None;
            }
            let list = El(lists.GetElement(0).ok()?);
            if list.0.CurrentControlType().ok()? != UIA_ListControlTypeId
                || list.pid()? != expected_pid
            {
                return None;
            }
            let scope_runtime_id = list.runtime_id()?;
            let scope_handle = handle_of(&list)?;
            if scope_handle != 0 && scope_handle != expected_window {
                return None;
            }
            let all = a.CreateTrueCondition().ok()?;
            let rows = list.0.FindAll(TreeScope_Children, &all).ok()?;
            let count = usize::try_from(rows.Length().ok()?).ok()?;
            if expired() || count > limits.max_rows {
                return None;
            }
            let mut collector = TerminalRowCollector::new(*limits);
            for index in 0..count {
                if expired() {
                    return None;
                }
                let Ok(row) = rows.GetElement(index as i32) else {
                    continue;
                };
                if row.CurrentControlType().ok()? != UIA_ListItemControlTypeId
                    || row.CurrentProcessId().ok()? != expected_pid
                {
                    continue;
                }
                let Ok(text) = row.CurrentName() else {
                    continue;
                };
                if collector.push(text.len(), || text.to_string()) == RowPush::Refused {
                    return None;
                }
            }
            let text = collector.finish()?;
            Some(TerminalRows {
                scope_runtime_id,
                scope_native_window_handle: scope_handle,
                text,
            })
        }
    }

    /// Guarded `ValuePattern.SetValue`: writes `text` only when the element is positively not a
    /// password field, its value is writable and the current value is empty.
    ///
    /// - `None`: password state unknown or true, no `ValuePattern`, or a property read failed.
    /// - `Some(false)`: read-only, not empty, or the `SetValue` call failed.
    /// - `Some(true)`: written.
    pub fn set_value_if_empty(&self, text: &str) -> Option<bool> {
        self.set_value_if_empty_until(text, None)
    }

    /// [`El::set_value_if_empty`] that also refuses (`Some(false)`) when `deadline` has passed
    /// by the time the preconditions have been read.
    pub fn set_value_if_empty_until(&self, text: &str, deadline: Option<Instant>) -> Option<bool> {
        if self.password_state() != Some(false) {
            return None;
        }
        let v = self.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId)?;
        let read_only = b(unsafe { v.CurrentIsReadOnly() })?;
        let empty = unsafe { v.CurrentValue() }.ok()?.is_empty();
        if read_only || !empty || deadline.is_some_and(|d| Instant::now() >= d) {
            return Some(false);
        }
        let value = ZeroedBstr::new(text);
        Some(unsafe { v.SetValue(value.bstr()) }.is_ok())
    }
}

/// A `BSTR` copy of text that may be a secret. The UTF-16 buffer is zeroed before the system
/// frees it, and so is the temporary it was built from.
pub(super) struct ZeroedBstr(BSTR);

impl ZeroedBstr {
    pub(super) fn new(text: &str) -> Self {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        let bstr = BSTR::from_wide(&units);
        wipe_units(&mut units);
        Self(bstr)
    }

    pub(super) fn bstr(&self) -> &BSTR {
        &self.0
    }
}

impl Drop for ZeroedBstr {
    fn drop(&mut self) {
        // The buffer is this value's own allocation; the field is freed after these writes.
        let units = self.0.len();
        let raw = self.0.as_ptr() as *mut u16;
        for i in 0..units {
            // SAFETY: `i` is below the BSTR's length, so the write stays inside its buffer.
            unsafe { std::ptr::write_volatile(raw.add(i), 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

fn wipe_units(units: &mut [u16]) {
    for unit in units.iter_mut() {
        // SAFETY: `unit` is a valid, exclusive reference; the volatile write is not elided.
        unsafe { std::ptr::write_volatile(unit, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// An `i32` `VARIANT` (`VT_I4`), used for property conditions.
pub(super) fn variant_i32(v: i32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_I4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { lVal: v },
            }),
        },
    }
}

/// The element that currently has keyboard focus anywhere on the desktop (the raw
/// `GetFocusedElement`, not scoped to a process; `focused_editor` is the pid-scoped search).
pub fn focused_element() -> Option<El> {
    let a = automation()?;
    unsafe { a.GetFocusedElement() }.ok().map(El)
}

/// The element for the window or control `hwnd` if its own native window handle is `hwnd`
/// (`element_from_hwnd` also returns a nearby element when `hwnd` has no UIA provider of its own).
pub fn find_by_native_window_handle(hwnd: isize) -> Option<El> {
    let el = element_from_hwnd(hwnd).ok()?;
    (el.native_hwnd() == Some(hwnd)).then_some(el)
}

/// Hit-test the element at screen point `(x, y)` in physical pixels.
pub fn element_at_point(x: i32, y: i32) -> Result<El> {
    let a = automation().ok_or(Error::Unsupported("UI Automation unavailable"))?;
    unsafe { a.ElementFromPoint(POINT { x, y }) }
        .map(El)
        .map_err(|e| win_err(e, "ElementFromPoint"))
}

/// Evidence from a UI Automation hyperlink hit test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointLinkState {
    /// A visited element positively identified itself as a hyperlink.
    Link,
    /// Every visited control was readable & the walk reached the desktop root.
    NotLink,
    /// Lookup failed, tree completion was unproven, or the ancestor budget ended.
    Unknown,
}

/// Classify the hit element plus at most `max_ancestors` control-view ancestors.
/// Only a complete, readable walk to the desktop root proves `NotLink`.
/// An ancestor limit, failed control read, failed parent lookup, unavailable
/// root or failed root comparison returns `Unknown`; never infer absence from
/// a truncated walk. UIA calls are synchronous: use off the input-hook thread.
pub fn point_link_state(x: i32, y: i32, max_ancestors: usize) -> PointLinkState {
    let Some(a) = automation() else {
        return PointLinkState::Unknown;
    };
    unsafe {
        let Ok(mut current) = a.ElementFromPoint(POINT { x, y }) else {
            return PointLinkState::Unknown;
        };
        let Ok(root) = a.GetRootElement() else {
            return PointLinkState::Unknown;
        };
        let Ok(walker) = a.ControlViewWalker() else {
            return PointLinkState::Unknown;
        };
        for level in 0..=max_ancestors {
            match current.CurrentControlType() {
                Ok(kind) if kind == UIA_HyperlinkControlTypeId => return PointLinkState::Link,
                Ok(_) => {}
                Err(_) => return PointLinkState::Unknown,
            }
            match a.CompareElements(&current, &root) {
                Ok(same) if same.as_bool() => return PointLinkState::NotLink,
                Ok(_) => {}
                Err(_) => return PointLinkState::Unknown,
            }
            if level == max_ancestors {
                return PointLinkState::Unknown;
            }
            match walker.GetParentElement(&current) {
                Ok(parent) => current = parent,
                Err(_) => return PointLinkState::Unknown,
            }
        }
        PointLinkState::Unknown
    }
}

/// Whether the element at `(x, y)`, or one of its first `max_ancestors` control-view ancestors,
/// is a `Hyperlink`. A hit test usually lands on a text run inside the link, so the walk climbs.
/// Joins the MTA on the calling thread and answers `false` on any failure, so it is safe to call
/// from a helper thread (not from a low-level hook callback: UIA is slow). A walk of the hit
/// node plus 3 ancestors is `max_ancestors = 3`. Use [`point_link_state`] when
/// callers must distinguish proven absence from unavailable evidence.
pub fn point_is_hyperlink(x: i32, y: i32, max_ancestors: usize) -> bool {
    let Some(a) = automation() else { return false };
    unsafe {
        let Ok(mut current) = a.ElementFromPoint(POINT { x, y }) else {
            return false;
        };
        let Ok(walker) = a.ControlViewWalker() else {
            return false;
        };
        for level in 0..=max_ancestors {
            if current.CurrentControlType().ok() == Some(UIA_HyperlinkControlTypeId) {
                return true;
            }
            if level == max_ancestors {
                break;
            }
            match walker.GetParentElement(&current) {
                Ok(parent) => current = parent,
                Err(_) => break,
            }
        }
        false
    }
}

/// Probe: is the focused element a password field? `None` when nothing is focused or UIA cannot
/// answer. Single attempt; a caller that wants a retry (Chromium builds its tree lazily) repeats
/// the call.
pub fn focused_element_is_password() -> Option<bool> {
    focused_element()?.password_state()
}

/// Probe: is the focused element an editable text target (see [`El::is_editable`])? Single
/// attempt; the first probe of a Chromium app often only wakes its accessibility tree, so
/// callers typically re-probe after about 140 ms when this is `Some(false)`.
pub fn focused_element_editable() -> Option<bool> {
    focused_element()?.is_editable()
}

/// Probe: text of the focused editable field, with the current selection. Password fields and
/// non-editable elements give `None` (a password state UIA cannot read also gives `None`).
/// Text is read as UIA returns it, bounded to `max_chars` UTF-16 units on both the `TextPattern`
/// and the `ValuePattern` paths (the fallback is truncated at a character boundary). `field_text`
/// comes from `TextPattern` and falls back to `ValuePattern`; `selected_text` only from
/// `TextPattern`.
pub fn focused_field_context(max_chars: usize) -> Option<FocusedFieldText> {
    let el = focused_element()?;
    if el.password_state()? {
        return None;
    }
    if !el.is_editable()? {
        return None;
    }
    let text_pattern = el.pattern::<IUIAutomationTextPattern>(UIA_TextPatternId);
    let value_pattern = el.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId);
    let request = max_chars.min(i32::MAX as usize) as i32;
    unsafe {
        let field_text = text_pattern
            .as_ref()
            .and_then(|t| t.DocumentRange().ok())
            .and_then(|r| r.GetText(request).ok())
            .map(|t| t.to_string())
            .or_else(|| {
                value_pattern
                    .as_ref()
                    .and_then(|v| v.CurrentValue().ok())
                    .map(|t| t.to_string())
            })
            .map(|t| truncate_utf16(&t, max_chars));
        let selected_text = text_pattern
            .as_ref()
            .and_then(|t| t.GetSelection().ok())
            .and_then(|ranges| (ranges.Length().ok()? > 0).then_some(ranges))
            .and_then(|ranges| ranges.GetElement(0).ok())
            .and_then(|r| r.GetText(request).ok())
            .map(|t| t.to_string());
        Some(FocusedFieldText {
            field_text,
            selected_text,
        })
    }
}

/// As [`focused_field_context`], but `None` unless process `pid` owns the foreground window before
/// and after the read. The window's process, not the element's: web views and Store apps draw
/// their fields from another process than their window's.
pub fn focused_field_context_for(pid: i32, max_chars: usize) -> Option<FocusedFieldText> {
    let in_front = || super::sys::foreground_pid() == Some(pid);
    if !in_front() {
        return None;
    }
    let text = focused_field_context(max_chars)?;
    in_front().then_some(text)
}

/// Probe: the focused element's whole text as UIA returns it, with no editability gate and no
/// normalisation, for exact before/after comparison. `max_chars = None` reads without a cap
/// (UIA `-1`). Password fields give `None`. `TextPattern` first, `ValuePattern` as the fallback;
/// with a cap, the `ValuePattern` fallback is truncated to `max_chars` UTF-16 units too.
pub fn focused_field_raw_text(max_chars: Option<usize>) -> Option<String> {
    let el = focused_element()?;
    if el.password_state()? {
        return None;
    }
    let request = max_chars.map_or(-1, |n| n.min(i32::MAX as usize) as i32);
    unsafe {
        if let Some(text) = el
            .pattern::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .and_then(|t| t.DocumentRange().ok())
            .and_then(|r| r.GetText(request).ok())
            .map(|t| t.to_string())
        {
            return Some(text);
        }
    }
    el.value_text().map(|t| match max_chars {
        Some(n) => truncate_utf16(&t, n),
        None => t,
    })
}

pub fn same(a: &El, b: &El) -> bool {
    automation()
        .and_then(|au| unsafe { au.CompareElements(&a.0, &b.0) }.ok())
        .is_some_and(|x| x.as_bool())
}

/// Whether the element supports a pattern that presses, toggles, selects or expands it.
fn press_capable(el: &El) -> bool {
    el.pattern::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
        .is_some()
        || el
            .pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            .is_some()
        || el
            .pattern::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            .is_some()
        || el
            .pattern::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
            .is_some()
}

/// Adds the scroll and focus capabilities to `caps` and builds the node. Shared by `read_node`
/// and `read_node_passive`, so both report the remaining fields identically.
fn raw_node(
    el: &El,
    native: &str,
    secure: bool,
    value: Option<String>,
    mut caps: Vec<String>,
) -> RawNode {
    if el
        .pattern::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
        .is_some()
    {
        caps.push("scroll".into());
    }
    if b(unsafe { el.0.CurrentIsKeyboardFocusable() }).unwrap_or(false) {
        caps.push("focus".into());
    }
    RawNode {
        role: normalize_role(native).into(),
        native_role: format!("UIA_{native}"),
        subrole: s(unsafe { el.0.CurrentClassName() }),
        name: s(unsafe { el.0.CurrentName() }),
        value,
        description: s(unsafe { el.0.CurrentHelpText() }),
        identifier: s(unsafe { el.0.CurrentAutomationId() }),
        enabled: b(unsafe { el.0.CurrentIsEnabled() }),
        secure,
        frame: el.rect(),
        caps,
    }
}

/// [`read_node`] for a passive snapshot, which feeds a decision that a view holds nothing
/// sensitive and nothing editable, so it fails closed: `None` (a gap the walk marks truncated,
/// or an error for the root) when the password flag or a present `ValuePattern` read-only flag
/// cannot be read, or when an Edit or Document control's focusability cannot be
/// read. An element that legitimately has no `ValuePattern` is an ordinary read-only element,
/// and a node is given `set_value` and `insert_text` whenever [`El::is_editable`]'s decision
/// (the same `editable_decision`) says it is an editable target.
pub fn read_node_passive(el: &El) -> Option<RawNode> {
    let ct = unsafe { el.0.CurrentControlType() }.ok()?;
    let native = control_name(ct.0);
    let secure = el.password_state()?;
    let mut caps: Vec<String> = vec![];
    if press_capable(el) {
        caps.push("press".into());
    }
    let mut value = None;
    let mut value_read_only = None;
    let value_pattern = el
        .pattern_checked::<IUIAutomationValuePattern>(UIA_ValuePatternId)
        .ok()?;
    if let Some(v) = value_pattern {
        value_read_only = Some(b(unsafe { v.CurrentIsReadOnly() })?);
        if !secure {
            value = unsafe { v.CurrentValue() }
                .ok()
                .map(|x| x.to_string())
                .filter(|x| !x.is_empty());
        }
    }
    let has_text_edit = el
        .pattern_checked::<IUIAutomationTextEditPattern>(UIA_TextEditPatternId)
        .ok()?
        .is_some();
    let text_control = ct == UIA_EditControlTypeId || ct == UIA_DocumentControlTypeId;
    let keyboard_focusable = match el.is_keyboard_focusable() {
        Some(focusable) => focusable,
        None if text_control => return None,
        None => false,
    };
    if editable_decision(
        text_control,
        keyboard_focusable,
        value_read_only,
        has_text_edit,
    ) {
        if !unproven_document(
            ct == UIA_DocumentControlTypeId,
            value_read_only,
            has_text_edit,
        ) {
            caps.push("editable".into());
        }
        caps.push("set_value".into());
        caps.push("insert_text".into());
    }
    Some(raw_node(el, native, secure, value, caps))
}

/// A field counts as secure unless UIA says it is not.
fn is_secure(password: Option<bool>) -> bool {
    password != Some(false)
}

pub fn read_node(el: &El) -> Option<RawNode> {
    let ct = unsafe { el.0.CurrentControlType() }.ok()?;
    let native = control_name(ct.0);
    let secure = el.is_password();
    let mut caps: Vec<String> = vec![];
    if press_capable(el) {
        caps.push("press".into());
    }
    let mut value = None;
    if let Some(v) = el.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
        if !secure {
            match unsafe { v.CurrentValue() } {
                Ok(x) => value = Some(x.to_string()).filter(|x| !x.is_empty()),
                Err(_) => caps.push("value_unreadable".into()),
            }
        }
        if !b(unsafe { v.CurrentIsReadOnly() }).unwrap_or(true) {
            caps.push("set_value".into());
            caps.push("insert_text".into());
        }
    }
    // Text can be written into it: what tells a composer or a cell from a page to be read.
    let read_only = el
        .pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId)
        .and_then(|v| b(unsafe { v.CurrentIsReadOnly() }));
    let text_edit = el
        .pattern::<IUIAutomationTextEditPattern>(UIA_TextEditPatternId)
        .is_some();
    let document = ct == UIA_DocumentControlTypeId;
    if el.is_editable() == Some(true) && !unproven_document(document, read_only, text_edit) {
        caps.push("editable".into());
    }
    Some(raw_node(el, native, secure, value, caps))
}

fn is_text_role(role: &str) -> bool {
    matches!(role, "UIA_Edit" | "UIA_Document" | "UIA_ComboBox")
}

/// The focused element of `pid`, resolved to an editable control. The global UIA
/// focus only describes the foreground app, so a background app is searched for
/// the element that has keyboard focus inside its own window.
pub fn focused_editor(pid: i32, window_root: Option<El>) -> Option<El> {
    let a = automation()?;
    if let Ok(f) = unsafe { a.GetFocusedElement() } {
        let f = El(f);
        if f.pid() == Some(pid) {
            return Some(f);
        }
    }
    let root = window_root?;
    let mut budget = 500usize;
    find_focus(&root, 8, &mut budget)
}

fn find_focus(root: &El, depth: usize, budget: &mut usize) -> Option<El> {
    for c in root.children() {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        if c.has_focus() {
            return Some(c);
        }
        if depth > 0 {
            if let Some(f) = find_focus(&c, depth - 1, budget) {
                return Some(f);
            }
        }
    }
    None
}

pub fn semantic(el: &El, action: &Action) -> Result<String> {
    match action {
        Action::Press => {
            if let Some(p) = el.pattern::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
                unsafe { p.Invoke() }.map_err(|e| win_err(e, "Invoke"))?;
                return Ok("InvokePattern".into());
            }
            if let Some(p) = el.pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
                unsafe { p.Toggle() }.map_err(|e| win_err(e, "Toggle"))?;
                return Ok("TogglePattern".into());
            }
            if let Some(p) =
                el.pattern::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            {
                unsafe { p.Select() }.map_err(|e| win_err(e, "Select"))?;
                return Ok("SelectionItemPattern".into());
            }
            if let Some(p) =
                el.pattern::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
            {
                unsafe { p.Expand() }.map_err(|e| win_err(e, "Expand"))?;
                return Ok("ExpandCollapsePattern".into());
            }
            Err(Error::Unsupported("no press pattern"))
        }
        Action::SetValue(v) => {
            if el.is_password() {
                return Err(Error::Blocked("secure field".into()));
            }
            let p: IUIAutomationValuePattern = el
                .pattern(UIA_ValuePatternId)
                .ok_or(Error::Unsupported("no ValuePattern"))?;
            if b(unsafe { p.CurrentIsReadOnly() }).unwrap_or(true) {
                return Err(Error::Unsupported("value is read-only"));
            }
            let value = ZeroedBstr::new(v.as_str());
            let written = unsafe { p.SetValue(value.bstr()) };
            written.map_err(|e| win_err(e, "SetValue"))?;
            Ok("ValuePattern".into())
        }
        Action::Scroll { dx, dy } => {
            let p: IUIAutomationScrollPattern = el
                .pattern(UIA_ScrollPatternId)
                .ok_or(Error::Unsupported("no ScrollPattern"))?;
            let amt = |d: f64| {
                if d > 0.0 {
                    ScrollAmount_LargeIncrement
                } else if d < 0.0 {
                    ScrollAmount_LargeDecrement
                } else {
                    ScrollAmount_NoAmount
                }
            };
            unsafe { p.Scroll(amt(*dx), amt(*dy)) }.map_err(|e| win_err(e, "Scroll"))?;
            Ok("ScrollPattern".into())
        }
        Action::Focus => {
            let ready = focus_precheck(el)?;
            set_focus_raw(ready)
        }
        _ => Err(Error::Unsupported("not a semantic action")),
    }
}

/// Proof that [`focus_precheck`] succeeded for one element; required by
/// [`set_focus_raw`], so the effect cannot be called without its reads.
pub struct FocusReady<'a>(&'a El);

/// The reads of `semantic(el, Action::Focus)`, with no effect: `el.pid()` (a
/// cross-process provider read that can block; made first) and the foreground
/// process id (an OS call; made last). SetFocus can pull a background window
/// forward, so it is allowed only inside the app that is already foreground.
/// `Err` means SetFocus was not and will not be called. Unlike the original
/// `semantic(Focus)`, `el.pid()` is read even when there is no foreground
/// process (the original short-circuited).
pub fn focus_precheck(el: &El) -> Result<FocusReady<'_>> {
    // The provider read comes first (it can take up to the provider deadline); the
    // cheap OS foreground read comes last, immediately before the verdict, so the
    // time between the foreground check and the caller's SetFocus is as short as
    // this function can make it.
    let element_pid = el.pid();
    let fg = super::sys::foreground_pid();
    if fg.is_some() && fg == element_pid {
        Ok(FocusReady(el))
    } else {
        Err(Error::Unsupported(
            "element is not in the foreground app (SetFocus would activate it)",
        ))
    }
}

/// Exactly one provider call: `IUIAutomationElement::SetFocus`. No reads before
/// or after. The call may block in a hung provider and complete late; a caller
/// that stopped waiting must treat that as "issued, outcome unknown".
pub fn set_focus_raw(ready: FocusReady<'_>) -> Result<String> {
    let FocusReady(element) = ready;
    unsafe { element.0.SetFocus() }.map_err(|e| win_err(e, "SetFocus"))?;
    Ok("SetFocus".into())
}

pub fn field_text(el: &El) -> Option<FieldText> {
    if el.is_password() {
        return None;
    }
    // TextPattern first (document text and selection), ValuePattern as the fallback.
    if let Some(tp) = el.pattern::<IUIAutomationTextPattern>(UIA_TextPatternId) {
        if let Some(ft) = text_pattern_read(&tp) {
            return Some(ft);
        }
    }
    let v = el.value_text()?;
    (v.len() <= MAX_PROOF_BYTES).then_some(FieldText {
        text: v,
        source: Some(TextSource::Value),
        selection: None,
    })
}

fn text_pattern_read(tp: &IUIAutomationTextPattern) -> Option<FieldText> {
    unsafe {
        let doc = tp.DocumentRange().ok()?;
        // One unit past the limit shows an oversized document; it is refused, never cut.
        let units = doc.GetText(get_text_request_len(MAX_PROOF_BYTES)).ok()?;
        let text = match classify_read(units.len(), MAX_PROOF_BYTES, || units.to_string()) {
            TextRead::Text(text) => text,
            TextRead::Absent | TextRead::TooLarge => return None,
        };
        let mut selection = None;
        if let Ok(sels) = tp.GetSelection() {
            if sels.Length().unwrap_or(0) > 0 {
                if let Ok(sel) = sels.GetElement(0) {
                    let len = sel
                        .GetText(MAX_PROOF_BYTES as i32)
                        .ok()
                        .map(|t| t.to_string().encode_utf16().count());
                    // start = text between the document start and the selection start
                    let pre = doc.Clone().ok()?;
                    if pre
                        .MoveEndpointByRange(
                            TextPatternRangeEndpoint_End,
                            &sel,
                            TextPatternRangeEndpoint_Start,
                        )
                        .is_ok()
                    {
                        let start = pre
                            .GetText(MAX_PROOF_BYTES as i32)
                            .ok()
                            .map(|t| t.to_string().encode_utf16().count());
                        if let (Some(st), Some(l)) = (start, len) {
                            selection = Some((st, l));
                        }
                    }
                }
            }
        }
        Some(FieldText {
            text,
            source: Some(TextSource::Value),
            selection,
        })
    }
}

/// Selection-exact native write on Windows exists only when replacing the whole
/// value is the same as replacing the selection: a writable ValuePattern on an
/// empty, non-password field. Anything else climbs to key events.
pub fn native_write_capable(el: &El) -> bool {
    if el.is_password() {
        return false;
    }
    let Some(role) = read_native_role(el) else {
        return false;
    };
    if !is_text_role(&role) {
        return false;
    }
    let Some(v) = el.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId) else {
        return false;
    };
    let writable = !b(unsafe { v.CurrentIsReadOnly() }).unwrap_or(true);
    let empty = unsafe { v.CurrentValue() }
        .map(|x| x.is_empty())
        .unwrap_or(false);
    writable && empty
}

fn read_native_role(el: &El) -> Option<String> {
    let ct = unsafe { el.0.CurrentControlType() }.ok()?;
    Some(format!("UIA_{}", control_name(ct.0)))
}

/// Where a field lives. A browser exposes the page URL as the value of its `Document` element,
/// so the nearest `Document` ancestor (within 64 hops) whose value is an http(s) URL gives the
/// origin. A `Document` with another kind of value (a rich-text control) is not a web page and
/// is skipped; with no web document above it the field is `Native`. A web document whose URL is
/// unreadable cannot be told from a native one, so a browser field with an unreadable URL is
/// `Native` only when no `Document` ancestor exists at all, and `Unknown` otherwise.
pub fn field_origin(el: &El) -> crate::secret::FieldOrigin {
    use crate::secret::{origin_of_url, FieldOrigin};
    let mut cur = Some(el.clone());
    let mut saw_document = false;
    for _ in 0..64 {
        let Some(e) = cur else { break };
        if unsafe { e.0.CurrentControlType() }.ok() == Some(UIA_DocumentControlTypeId) {
            saw_document = true;
            if let Some(o) = e.value_text().as_deref().and_then(origin_of_url) {
                return FieldOrigin::Web(o);
            }
        }
        cur = e.parent();
    }
    if saw_document {
        FieldOrigin::Unknown
    } else {
        FieldOrigin::Native
    }
}

/// Replace the whole value of a password or card field through its writable `ValuePattern`.
/// Never keystrokes; reads nothing back.
pub fn secret_write(el: &El, secret: &crate::secret::Secret) -> Result<()> {
    let v: IUIAutomationValuePattern = el
        .pattern(UIA_ValuePatternId)
        .ok_or(Error::Unsupported("no ValuePattern"))?;
    if b(unsafe { v.CurrentIsReadOnly() }).unwrap_or(true) {
        return Err(Error::Unsupported("value is read-only"));
    }
    let value = ZeroedBstr::new(secret.expose());
    let written = unsafe { v.SetValue(value.bstr()) };
    written.map_err(|e| win_err(e, "SetValue"))
}

/// Writes only where [`El::set_value_if_empty`] writes: not a password, writable and empty.
pub fn native_write(el: &El, text: &str) -> Result<()> {
    match el.set_value_if_empty(text) {
        Some(true) => Ok(()),
        Some(false) => Err(Error::Unsupported(
            "value is read-only, not empty, or the write failed",
        )),
        None => Err(Error::Blocked(
            "secure, unknown or unsupported field".into(),
        )),
    }
}

#[cfg(test)]
mod secure_field_tests {
    #[test]
    fn a_field_whose_password_flag_cannot_be_read_is_secure() {
        assert!(super::is_secure(None));
        assert!(super::is_secure(Some(true)));
        assert!(!super::is_secure(Some(false)));
    }

    #[test]
    fn the_temporary_units_of_a_secret_copy_are_wiped() {
        let mut units: Vec<u16> = "hunter2".encode_utf16().collect();
        super::wipe_units(&mut units);
        assert!(units.iter().all(|u| *u == 0));
        assert_eq!(units.len(), 7);
    }
}
