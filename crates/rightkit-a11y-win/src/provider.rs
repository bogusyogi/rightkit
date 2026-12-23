use std::ptr;
use std::sync::Arc;

use windows::Win32::Foundation::{E_ACCESSDENIED, E_OUTOFMEMORY, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Accessibility::{
    NavigateDirection_FirstChild as NAVIGATE_DIRECTION_FIRST_CHILD,
    NavigateDirection_LastChild as NAVIGATE_DIRECTION_LAST_CHILD,
    NavigateDirection_NextSibling as NAVIGATE_DIRECTION_NEXT_SIBLING,
    NavigateDirection_Parent as NAVIGATE_DIRECTION_PARENT,
    NavigateDirection_PreviousSibling as NAVIGATE_DIRECTION_PREVIOUS_SIBLING,
    UIA_AutomationIdPropertyId as UIA_AUTOMATION_ID_PROPERTY_ID,
    UIA_ClassNamePropertyId as UIA_CLASS_NAME_PROPERTY_ID,
    UIA_ControlTypePropertyId as UIA_CONTROL_TYPE_PROPERTY_ID,
    UIA_FrameworkIdPropertyId as UIA_FRAMEWORK_ID_PROPERTY_ID,
    UIA_HasKeyboardFocusPropertyId as UIA_HAS_KEYBOARD_FOCUS_PROPERTY_ID,
    UIA_HelpTextPropertyId as UIA_HELP_TEXT_PROPERTY_ID,
    UIA_IsContentElementPropertyId as UIA_IS_CONTENT_ELEMENT_PROPERTY_ID,
    UIA_IsControlElementPropertyId as UIA_IS_CONTROL_ELEMENT_PROPERTY_ID,
    UIA_IsEnabledPropertyId as UIA_IS_ENABLED_PROPERTY_ID,
    UIA_IsKeyboardFocusablePropertyId as UIA_IS_KEYBOARD_FOCUSABLE_PROPERTY_ID,
    UIA_IsOffscreenPropertyId as UIA_IS_OFFSCREEN_PROPERTY_ID,
    UIA_IsPasswordPropertyId as UIA_IS_PASSWORD_PROPERTY_ID,
    UIA_NamePropertyId as UIA_NAME_PROPERTY_ID,
};
use windows::Win32::UI::WindowsAndMessaging::WM_GETOBJECT;
use windows::core::{
    BOOL, BSTR, ComObject, Error, HRESULT, IUnknown, IUnknownImpl, Interface, PCWSTR, Result,
    implement,
};

use rightkit_win_ui::raii::{hwnd_from_key, hwnd_key};

use super::{Element, HOST, Host, Kind, Snapshot, snapshot};

pub fn get_object(
    host: &'static Host,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if message != WM_GETOBJECT || lparam.0 as i32 != UiaRootObjectId {
        return None;
    }
    HOST.get_or_init(|| host);
    let provider = root_of(hwnd_key(hwnd))
        .cast::<IRawElementProviderSimple>()
        .ok()?;
    // SAFETY: `hwnd`, `wparam` and `lparam` are the window procedure's own WM_GETOBJECT arguments, and
    // `provider` is a live provider object that the call takes its own reference to.
    Some(unsafe { UiaReturnRawElementProvider(hwnd, wparam, lparam, &provider) })
}

fn gone() -> Error {
    Error::from(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn control_type(kind: Kind) -> UIA_CONTROLTYPE_ID {
    match kind {
        Kind::Pane => UIA_PaneControlTypeId,
        Kind::Group => UIA_GroupControlTypeId,
        Kind::Button => UIA_ButtonControlTypeId,
        Kind::Edit => UIA_EditControlTypeId,
        Kind::ListItem => UIA_ListItemControlTypeId,
        Kind::Text => UIA_TextControlTypeId,
        Kind::Image => UIA_ImageControlTypeId,
        Kind::Progress => UIA_ProgressBarControlTypeId,
    }
}

fn property(element: &Element, id: UIA_PROPERTY_ID) -> VARIANT {
    match id {
        UIA_NAME_PROPERTY_ID => VARIANT::from(BSTR::from(element.name.as_str())),
        UIA_AUTOMATION_ID_PROPERTY_ID => VARIANT::from(BSTR::from(element.id.as_str())),
        UIA_CONTROL_TYPE_PROPERTY_ID => VARIANT::from(control_type(element.kind).0),
        UIA_HELP_TEXT_PROPERTY_ID => VARIANT::from(BSTR::from(element.help().as_str())),
        UIA_CLASS_NAME_PROPERTY_ID => {
            VARIANT::from(BSTR::from(HOST.get().map_or("", |host| host.class_name)))
        }
        UIA_FRAMEWORK_ID_PROPERTY_ID => {
            VARIANT::from(BSTR::from(HOST.get().map_or("", |host| host.framework_id)))
        }
        UIA_IS_ENABLED_PROPERTY_ID => VARIANT::from(element.enabled),
        UIA_IS_OFFSCREEN_PROPERTY_ID => {
            VARIANT::from(HOST.get().is_some_and(|host| (host.offscreen)()))
        }
        UIA_IS_PASSWORD_PROPERTY_ID
        | UIA_IS_KEYBOARD_FOCUSABLE_PROPERTY_ID
        | UIA_HAS_KEYBOARD_FOCUS_PROPERTY_ID => VARIANT::from(false),
        UIA_IS_CONTROL_ELEMENT_PROPERTY_ID | UIA_IS_CONTENT_ELEMENT_PROPERTY_ID => {
            VARIANT::from(true)
        }
        _ => VARIANT::default(),
    }
}

fn rect(element: &Element) -> UiaRect {
    let [left, top, right, bottom] = element.bounds;
    UiaRect {
        left: f64::from(left),
        top: f64::from(top),
        width: f64::from((right - left).max(0)),
        height: f64::from((bottom - top).max(0)),
    }
}

fn runtime_id(index: usize) -> Result<*mut SAFEARRAY> {
    let values = [
        UiaAppendRuntimeId as i32,
        i32::try_from(index + 1).unwrap_or(i32::MAX),
    ];
    // SAFETY: SafeArrayCreateVector takes plain values and answers null when it cannot allocate.
    let array = unsafe { SafeArrayCreateVector(VT_I4, 0, values.len() as u32) };
    if array.is_null() {
        return Err(Error::from(E_OUTOFMEMORY));
    }
    for (position, value) in values.iter().enumerate() {
        let at = position as i32;
        // SAFETY: `array` is the live vector created above, `at` is a live index inside its two elements and
        // `value` points at a live i32 of the vector's element type.
        let put = unsafe { SafeArrayPutElement(array, &at, ptr::from_ref(value).cast()) };
        if let Err(error) = put {
            // SAFETY: `array` is the vector created above and is not used again.
            let destroyed = unsafe { SafeArrayDestroy(array) };
            drop(destroyed);
            return Err(error);
        }
    }
    Ok(array)
}

fn root_of(window: isize) -> IRawElementProviderFragmentRoot {
    ComObject::new(Root { window }).to_interface::<IRawElementProviderFragmentRoot>()
}

fn fragment_of(window: isize, snap: &Snapshot, index: usize) -> IRawElementProviderFragment {
    ComObject::new(Node {
        window,
        index,
        id: snap.items[index].id.clone(),
    })
    .to_interface::<IRawElementProviderFragment>()
}

fn fragment_at(
    window: isize,
    snap: &Snapshot,
    index: Option<usize>,
) -> Result<IRawElementProviderFragment> {
    index
        .map(|index| fragment_of(window, snap, index))
        .ok_or_else(Error::empty)
}

fn neighbour(snap: &Snapshot, index: usize, step: isize) -> Option<usize> {
    let list = snap.children(snap.items[index].parent);
    let at = list.iter().position(|item| *item == index)? as isize + step;
    usize::try_from(at)
        .ok()
        .and_then(|at| list.get(at).copied())
}

fn deepest(snap: &Snapshot, x: f64, y: f64) -> Option<usize> {
    snap.items
        .iter()
        .enumerate()
        .filter(|(_, element)| {
            let [left, top, right, bottom] = element.bounds;
            x >= f64::from(left)
                && x < f64::from(right)
                && y >= f64::from(top)
                && y < f64::from(bottom)
        })
        .map(|(index, _)| index)
        .next_back()
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
struct Root {
    window: isize,
}

impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, _pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        Err(Error::empty())
    }

    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let snap = snapshot(self.window).ok_or_else(gone)?;
        Ok(property(&snap.root, id))
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        // SAFETY: the handle is the notch window this provider was made for; a window that is gone makes the
        // call fail.
        unsafe { UiaHostProviderFromHwnd(hwnd_from_key(self.window)) }
    }
}

impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let snap = snapshot(self.window).ok_or_else(gone)?;
        let children = snap.children(None);
        let picked = match direction {
            NAVIGATE_DIRECTION_FIRST_CHILD => children.first().copied(),
            NAVIGATE_DIRECTION_LAST_CHILD => children.last().copied(),
            _ => None,
        };
        fragment_at(self.window, &snap, picked)
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(ptr::null_mut())
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let snap = snapshot(self.window).ok_or_else(gone)?;
        Ok(rect(&snap.root))
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(root_of(self.window))
    }
}

impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let snap = snapshot(self.window).ok_or_else(gone)?;
        fragment_at(self.window, &snap, deepest(&snap, x, y))
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        Err(Error::empty())
    }
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IValueProvider)]
struct Node {
    window: isize,
    index: usize,
    id: String,
}

impl Node {
    fn read(&self) -> Result<(Arc<Snapshot>, usize)> {
        let snap = snapshot(self.window).ok_or_else(gone)?;
        let held = snap
            .items
            .get(self.index)
            .is_some_and(|element| element.id == self.id);
        if held {
            Ok((snap, self.index))
        } else {
            Err(gone())
        }
    }
}

impl IRawElementProviderSimple_Impl for Node_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        let (snap, index) = self.read()?;
        if pattern == UIA_ValuePatternId && snap.items[index].value.is_some() {
            let provider = self.to_interface::<IValueProvider>();
            return provider.cast::<IUnknown>();
        }
        Err(Error::empty())
    }

    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let (snap, index) = self.read()?;
        Ok(property(&snap.items[index], id))
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
}

impl IRawElementProviderFragment_Impl for Node_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let (snap, index) = self.read()?;
        let target = match direction {
            NAVIGATE_DIRECTION_PARENT => match snap.items[index].parent {
                Some(parent) => Some(parent),
                None => return root_of(self.window).cast::<IRawElementProviderFragment>(),
            },
            NAVIGATE_DIRECTION_FIRST_CHILD => snap.children(Some(index)).first().copied(),
            NAVIGATE_DIRECTION_LAST_CHILD => snap.children(Some(index)).last().copied(),
            NAVIGATE_DIRECTION_NEXT_SIBLING => neighbour(&snap, index, 1),
            NAVIGATE_DIRECTION_PREVIOUS_SIBLING => neighbour(&snap, index, -1),
            _ => None,
        };
        fragment_at(self.window, &snap, target)
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        let (_, index) = self.read()?;
        runtime_id(index)
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let (snap, index) = self.read()?;
        Ok(rect(&snap.items[index]))
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(root_of(self.window))
    }
}

impl IValueProvider_Impl for Node_Impl {
    fn SetValue(&self, _value: &PCWSTR) -> Result<()> {
        Err(Error::from(E_ACCESSDENIED))
    }

    fn Value(&self) -> Result<BSTR> {
        let (snap, index) = self.read()?;
        Ok(BSTR::from(snap.items[index].value.as_deref().unwrap_or("")))
    }

    fn IsReadOnly(&self) -> Result<BOOL> {
        Ok(BOOL(1))
    }
}
