use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard};

use windows::core::{
    implement, ComObject, Error, IUnknown, IUnknownImpl, Interface, Result, HRESULT,
};
use windows::Win32::Foundation::{E_OUTOFMEMORY, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::{
    IInvokeProvider, IInvokeProvider_Impl, IRawElementProviderFragment,
    IRawElementProviderFragmentRoot, IRawElementProviderFragmentRoot_Impl,
    IRawElementProviderFragment_Impl, IRawElementProviderSimple, IRawElementProviderSimple_Impl,
    LiveSetting, NavigateDirection, NavigateDirection_FirstChild, NavigateDirection_LastChild,
    NavigateDirection_NextSibling, NavigateDirection_Parent, NavigateDirection_PreviousSibling,
    ProviderOptions, ProviderOptions_ServerSideProvider, UIA_AutomationIdPropertyId,
    UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_HasKeyboardFocusPropertyId,
    UIA_InvokePatternId, UIA_IsContentElementPropertyId, UIA_IsControlElementPropertyId,
    UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId, UIA_LiveRegionChangedEventId,
    UIA_LiveSettingPropertyId, UIA_NamePropertyId, UIA_PaneControlTypeId, UiaAppendRuntimeId,
    UiaClientsAreListening, UiaDisconnectProvider, UiaHostProviderFromHwnd,
    UiaRaiseAutomationEvent, UiaRect, UiaReturnRawElementProvider, UiaRootObjectId,
    UIA_E_ELEMENTNOTAVAILABLE, UIA_PATTERN_ID, UIA_PROPERTY_ID,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, SetWindowLongPtrW, GWLP_WNDPROC, WM_GETOBJECT, WM_NCDESTROY,
    WNDPROC,
};

use crate::draw::VRect;
use crate::regions::Surface;

pub(crate) type Invoke = Arc<dyn Fn(u32) + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Live {
    Off,
    Polite,
    Assertive,
}

impl Live {
    fn setting(self) -> LiveSetting {
        match self {
            Live::Off => LiveSetting(0),
            Live::Polite => LiveSetting(1),
            Live::Assertive => LiveSetting(2),
        }
    }
}

pub(crate) struct Entry {
    pub id: u32,
    pub name: String,
    pub rect: VRect,
}

struct Tree {
    name: String,
    live: Live,
    x: f64,
    y: f64,
    scale: f64,
    body: Option<VRect>,
    children: Vec<Entry>,
}

impl Tree {
    fn screen(&self, rect: &VRect) -> UiaRect {
        UiaRect {
            left: self.x + f64::from(rect.x) * self.scale,
            top: self.y + f64::from(rect.y) * self.scale,
            width: f64::from(rect.w) * self.scale,
            height: f64::from(rect.h) * self.scale,
        }
    }

    fn child_at(&self, x: f64, y: f64) -> Option<u32> {
        self.children.iter().rev().find_map(|entry| {
            let r = self.screen(&entry.rect);
            let inside =
                x >= r.left && x <= r.left + r.width && y >= r.top && y <= r.top + r.height;
            inside.then_some(entry.id)
        })
    }
}

type Shared = Arc<Mutex<Tree>>;

fn lock(tree: &Shared) -> MutexGuard<'_, Tree> {
    tree.lock().unwrap_or_else(|e| e.into_inner())
}

fn gone() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn surface_key(surface: Surface) -> &'static str {
    match surface {
        Surface::Pill => "pill",
        Surface::Hint => "hint",
        Surface::Clip => "clip",
    }
}

fn runtime_id(id: u32) -> Result<*mut SAFEARRAY> {
    let values = [UiaAppendRuntimeId as i32, id as i32];
    unsafe {
        let array = SafeArrayCreateVector(VT_I4, 0, values.len() as u32);
        if array.is_null() {
            return Err(Error::from_hresult(E_OUTOFMEMORY));
        }
        for (index, value) in values.iter().enumerate() {
            SafeArrayPutElement(
                array,
                &(index as i32),
                (value as *const i32).cast::<c_void>(),
            )?;
        }
        Ok(array)
    }
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
struct Root {
    hwnd: isize,
    surface: Surface,
    tree: Shared,
    invoke: Invoke,
}

impl Root_Impl {
    fn child(&self, id: u32) -> IRawElementProviderFragment {
        let child = Child {
            surface: self.surface,
            id,
            tree: Arc::clone(&self.tree),
            invoke: Arc::clone(&self.invoke),
            root: self.to_interface::<IRawElementProviderFragmentRoot>(),
        };
        ComObject::new(child).to_interface::<IRawElementProviderFragment>()
    }
}

impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, _pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        Err(Error::empty())
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let tree = lock(&self.tree);
        Ok(if property == UIA_NamePropertyId {
            VARIANT::from(tree.name.as_str())
        } else if property == UIA_ControlTypePropertyId {
            VARIANT::from(UIA_PaneControlTypeId.0)
        } else if property == UIA_LiveSettingPropertyId {
            VARIANT::from(tree.live.setting().0)
        } else if property == UIA_AutomationIdPropertyId {
            VARIANT::from(surface_key(self.surface))
        } else if [
            UIA_IsControlElementPropertyId,
            UIA_IsContentElementPropertyId,
            UIA_IsEnabledPropertyId,
        ]
        .contains(&property)
        {
            VARIANT::from(true)
        } else if [
            UIA_IsKeyboardFocusablePropertyId,
            UIA_HasKeyboardFocusPropertyId,
        ]
        .contains(&property)
        {
            VARIANT::from(false)
        } else {
            VARIANT::default()
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        unsafe { UiaHostProviderFromHwnd(HWND(self.hwnd as *mut c_void)) }
    }
}

impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let id = {
            let tree = lock(&self.tree);
            let child = if direction == NavigateDirection_FirstChild {
                tree.children.first()
            } else if direction == NavigateDirection_LastChild {
                tree.children.last()
            } else {
                None
            };
            child.map(|entry| entry.id)
        };
        id.map(|id| self.child(id)).ok_or_else(Error::empty)
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let tree = lock(&self.tree);
        Ok(tree.body.map_or(
            UiaRect {
                left: 0.0,
                top: 0.0,
                width: 0.0,
                height: 0.0,
            },
            |body| tree.screen(&body),
        ))
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.to_interface::<IRawElementProviderFragmentRoot>())
    }
}

impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let id = lock(&self.tree).child_at(x, y);
        id.map(|id| self.child(id)).ok_or_else(Error::empty)
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        Err(Error::empty())
    }
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IInvokeProvider
)]
struct Child {
    surface: Surface,
    id: u32,
    tree: Shared,
    invoke: Invoke,
    root: IRawElementProviderFragmentRoot,
}

impl Child_Impl {
    fn sibling(&self, id: u32) -> IRawElementProviderFragment {
        let child = Child {
            surface: self.surface,
            id,
            tree: Arc::clone(&self.tree),
            invoke: Arc::clone(&self.invoke),
            root: self.root.clone(),
        };
        ComObject::new(child).to_interface::<IRawElementProviderFragment>()
    }
}

impl IRawElementProviderSimple_Impl for Child_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        if pattern == UIA_InvokePatternId {
            self.to_interface::<IInvokeProvider>().cast::<IUnknown>()
        } else {
            Err(Error::empty())
        }
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let tree = lock(&self.tree);
        let entry = tree
            .children
            .iter()
            .find(|entry| entry.id == self.id)
            .ok_or_else(gone)?;
        Ok(if property == UIA_NamePropertyId {
            VARIANT::from(entry.name.as_str())
        } else if property == UIA_ControlTypePropertyId {
            VARIANT::from(UIA_ButtonControlTypeId.0)
        } else if property == UIA_AutomationIdPropertyId {
            VARIANT::from(format!("{}-{}", surface_key(self.surface), self.id).as_str())
        } else if [
            UIA_IsControlElementPropertyId,
            UIA_IsContentElementPropertyId,
            UIA_IsEnabledPropertyId,
        ]
        .contains(&property)
        {
            VARIANT::from(true)
        } else if [
            UIA_IsKeyboardFocusablePropertyId,
            UIA_HasKeyboardFocusPropertyId,
        ]
        .contains(&property)
        {
            VARIANT::from(false)
        } else {
            VARIANT::default()
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
}

impl IRawElementProviderFragment_Impl for Child_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        if direction == NavigateDirection_Parent {
            return self.root.cast::<IRawElementProviderFragment>();
        }
        let id = {
            let tree = lock(&self.tree);
            let index = tree
                .children
                .iter()
                .position(|entry| entry.id == self.id)
                .ok_or_else(gone)?;
            let sibling = if direction == NavigateDirection_NextSibling {
                tree.children.get(index + 1)
            } else if direction == NavigateDirection_PreviousSibling {
                index.checked_sub(1).and_then(|i| tree.children.get(i))
            } else {
                None
            };
            sibling.map(|entry| entry.id)
        };
        id.map(|id| self.sibling(id)).ok_or_else(Error::empty)
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        runtime_id(self.id)
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let tree = lock(&self.tree);
        let entry = tree
            .children
            .iter()
            .find(|entry| entry.id == self.id)
            .ok_or_else(gone)?;
        Ok(tree.screen(&entry.rect))
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.root.clone())
    }
}

impl IInvokeProvider_Impl for Child_Impl {
    fn Invoke(&self) -> Result<()> {
        let present = lock(&self.tree)
            .children
            .iter()
            .any(|entry| entry.id == self.id);
        if !present {
            return Err(gone());
        }
        (self.invoke)(self.id);
        Ok(())
    }
}

struct Held(IRawElementProviderSimple);

unsafe impl Send for Held {}
unsafe impl Sync for Held {}

struct Hosted {
    hwnd: isize,
    old: isize,
    root: Held,
}

static HOSTED: Mutex<Vec<Hosted>> = Mutex::new(Vec::new());

fn hosted() -> MutexGuard<'static, Vec<Hosted>> {
    HOSTED.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "system" fn host_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let key = hwnd.0 as isize;
    let found = hosted()
        .iter()
        .find(|entry| entry.hwnd == key)
        .map(|entry| (entry.old, entry.root.0.clone()));
    let Some((old, root)) = found else {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };
    if message == WM_GETOBJECT && lparam.0 as i32 == UiaRootObjectId {
        return unsafe { UiaReturnRawElementProvider(hwnd, wparam, lparam, &root) };
    }
    if message == WM_NCDESTROY {
        hosted().retain(|entry| entry.hwnd != key);
        unsafe {
            UiaReturnRawElementProvider(
                hwnd,
                WPARAM(0),
                LPARAM(0),
                None::<&IRawElementProviderSimple>,
            );
            let _ = UiaDisconnectProvider(&root);
        }
    }
    let previous: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(old) };
    unsafe { CallWindowProcW(previous, hwnd, message, wparam, lparam) }
}

pub(crate) struct Provider {
    tree: Shared,
    root: Held,
}

pub(crate) fn install(hwnd: isize, surface: Surface, invoke: Invoke) -> Option<Provider> {
    if hwnd == 0 {
        return None;
    }
    let tree = Arc::new(Mutex::new(Tree {
        name: String::new(),
        live: Live::Off,
        x: 0.0,
        y: 0.0,
        scale: 1.0,
        body: None,
        children: Vec::new(),
    }));
    let object = ComObject::new(Root {
        hwnd,
        surface,
        tree: Arc::clone(&tree),
        invoke,
    });
    let root = object.to_interface::<IRawElementProviderSimple>();
    let mut registry = hosted();
    if registry.iter().any(|entry| entry.hwnd == hwnd) {
        return None;
    }
    let replacement = host_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
    let old = unsafe {
        SetWindowLongPtrW(
            HWND(hwnd as *mut c_void),
            GWLP_WNDPROC,
            replacement as usize as isize,
        )
    };
    if old == 0 {
        return None;
    }
    registry.push(Hosted {
        hwnd,
        old,
        root: Held(root.clone()),
    });
    Some(Provider {
        tree,
        root: Held(root),
    })
}

impl Provider {
    pub(crate) fn set_frame(&self, x: i32, y: i32, scale: f32) {
        let mut tree = lock(&self.tree);
        tree.x = f64::from(x);
        tree.y = f64::from(y);
        tree.scale = if scale.is_finite() && scale > 0.0 {
            f64::from(scale)
        } else {
            1.0
        };
    }

    pub(crate) fn set_children(&self, body: Option<VRect>, children: Vec<Entry>) {
        let mut tree = lock(&self.tree);
        tree.body = body;
        tree.children = children;
    }

    pub(crate) fn set_state(&self, name: &str, live: Live, announce: bool) {
        let changed = {
            let mut tree = lock(&self.tree);
            let changed = tree.name != name || tree.live != live;
            let had_name = !tree.name.is_empty();
            if changed {
                tree.name.clear();
                tree.name.push_str(name);
                tree.live = live;
            }
            changed && announce && had_name
        };
        if changed && unsafe { UiaClientsAreListening() }.as_bool() {
            let _ = unsafe { UiaRaiseAutomationEvent(&self.root.0, UIA_LiveRegionChangedEventId) };
        }
    }
}
