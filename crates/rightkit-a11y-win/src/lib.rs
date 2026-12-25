#![cfg(windows)]

mod provider;

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible};

pub use provider::get_object;

pub struct Host {
    pub class_name: &'static str,
    pub framework_id: &'static str,
    pub base: fn(isize) -> Option<(Element, Tree)>,
    pub offscreen: fn() -> bool,
}

static HOST: OnceLock<&'static Host> = OnceLock::new();

pub type Bounds = [i32; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pane,
    Group,
    Button,
    Edit,
    ListItem,
    Text,
    Image,
    Progress,
}

#[derive(Clone, Debug)]
pub struct Element {
    pub id: String,
    pub parent: Option<usize>,
    pub kind: Kind,
    pub name: String,
    pub value: Option<String>,
    pub attrs: Vec<(String, String)>,
    pub bounds: Bounds,
    pub enabled: bool,
}

impl Element {
    pub fn new(id: impl Into<String>, kind: Kind, bounds: Bounds) -> Self {
        Self {
            id: id.into(),
            parent: None,
            kind,
            name: String::new(),
            value: None,
            attrs: Vec::new(),
            bounds,
            enabled: true,
        }
    }

    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    pub fn valued(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn attr(mut self, key: &str, value: impl ToString) -> Self {
        self.attrs.push((key.to_string(), value.to_string()));
        self
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    pub fn help(&self) -> String {
        self.attrs
            .iter()
            .map(|(key, value)| format!("{key}={}", value.replace(['\r', '\n'], " ")))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Default)]
pub struct Tree {
    items: Vec<Element>,
}

impl Tree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, parent: Option<usize>, mut element: Element) -> usize {
        element.parent = parent;
        self.items.push(element);
        self.items.len() - 1
    }

    pub fn last_mut(&mut self) -> Option<&mut Element> {
        self.items.last_mut()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn items(&self) -> &[Element] {
        &self.items
    }
}

pub struct Snapshot {
    pub root: Element,
    pub items: Vec<Element>,
}

impl Snapshot {
    pub fn children(&self, parent: Option<usize>) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, element)| element.parent == parent)
            .map(|(index, _)| index)
            .collect()
    }
}

static AREAS: Mutex<Vec<(&'static str, Vec<Element>)>> = Mutex::new(Vec::new());
static CACHE: Mutex<Option<(Instant, isize, Arc<Snapshot>)>> = Mutex::new(None);
const FRESH: Duration = Duration::from_millis(120);

pub fn publish(area: &'static str, tree: Tree) {
    let mut areas = AREAS.lock().unwrap_or_else(PoisonError::into_inner);
    areas.retain(|(held, _)| *held != area);
    if !tree.is_empty() {
        areas.push((area, tree.items));
    }
}

pub fn clear(area: &'static str) {
    AREAS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|(held, _)| *held != area);
}

pub fn shown(hwnd: HWND) -> Option<Bounds> {
    if !visible(hwnd) {
        return None;
    }
    frame(hwnd)
}

/// [`shown`] for a window held as its handle's value.
pub fn shown_key(window: isize) -> Option<Bounds> {
    shown(HWND(window as *mut core::ffi::c_void))
}

pub fn visible(hwnd: HWND) -> bool {
    // SAFETY: a plain query about a window handle; no pointer is involved.
    unsafe { IsWindowVisible(hwnd) }.as_bool()
}

/// Where the window is, whether or not it is visible.
pub fn frame(hwnd: HWND) -> Option<Bounds> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live, writable RECT.
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some([rect.left, rect.top, rect.right, rect.bottom])
}

pub fn square(centre: (f32, f32), half: f32, origin: (i32, i32)) -> Bounds {
    [
        origin.0 + (centre.0 - half).round() as i32,
        origin.1 + (centre.1 - half).round() as i32,
        origin.0 + (centre.0 + half).round() as i32,
        origin.1 + (centre.1 + half).round() as i32,
    ]
}

pub fn shifted(local: (f32, f32, f32, f32), origin: (i32, i32)) -> Bounds {
    [
        origin.0 + local.0.round() as i32,
        origin.1 + local.1.round() as i32,
        origin.0 + (local.0 + local.2).round() as i32,
        origin.1 + (local.1 + local.3).round() as i32,
    ]
}

pub(crate) fn snapshot(window: isize) -> Option<Arc<Snapshot>> {
    if let Some((at, key, held)) = CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        && *key == window
        && at.elapsed() < FRESH
    {
        return Some(held.clone());
    }
    let (root, tree) = (HOST.get()?.base)(window)?;
    let mut items = tree.items;
    for (_, area) in AREAS.lock().unwrap_or_else(PoisonError::into_inner).iter() {
        let shift = items.len();
        items.extend(area.iter().cloned().map(|mut element| {
            element.parent = element.parent.map(|parent| parent + shift);
            element
        }));
    }
    let built = Arc::new(Snapshot { root, items });
    *CACHE.lock().unwrap_or_else(PoisonError::into_inner) =
        Some((Instant::now(), window, built.clone()));
    Some(built)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_win_ui::raii::OwnedWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, WINDOW_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    /// A blank 40 by 20 window off every screen's usual area, destroyed on drop.
    fn window(style: WINDOW_STYLE) -> OwnedWindow {
        // SAFETY: a system class and static strings; no parent, menu or creation data.
        let made = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP | style,
                -4000,
                -4000,
                40,
                20,
                None,
                None,
                None,
                None,
            )
        };
        OwnedWindow::adopt(made.expect("a window"))
    }

    #[test]
    fn only_a_visible_window_is_shown_though_any_window_has_a_frame() {
        let hidden = window(WINDOW_STYLE(0));
        let open = window(WS_VISIBLE);
        let bounds = Some([-4000, -4000, -3960, -3980]);
        assert!(!visible(hidden.hwnd()));
        assert!(visible(open.hwnd()));
        assert_eq!(frame(hidden.hwnd()), bounds);
        assert_eq!(frame(open.hwnd()), bounds);
        assert_eq!(shown(hidden.hwnd()), None);
        assert_eq!(shown_key(hidden.key()), None);
        assert_eq!(shown_key(open.key()), bounds);
    }

    #[test]
    fn no_window_has_no_frame() {
        assert!(!visible(HWND::default()));
        assert_eq!(frame(HWND::default()), None);
        assert_eq!(shown_key(0), None);
    }

    #[test]
    fn help_lists_attributes_on_one_line_each() {
        let element = Element::new("a", Kind::Text, [0; 4])
            .attr("k", "one\ntwo")
            .attr("n", 3);
        assert_eq!(element.help(), "k=one two\nn=3");
    }

    #[test]
    fn children_follow_the_parent_index() {
        let mut tree = Tree::new();
        let top = tree.add(None, Element::new("top", Kind::Group, [0; 4]));
        tree.add(Some(top), Element::new("leaf", Kind::Text, [0; 4]));
        let snap = Snapshot {
            root: Element::new("root", Kind::Pane, [0; 4]),
            items: tree.items,
        };
        assert_eq!(snap.children(None), vec![0]);
        assert_eq!(snap.children(Some(top)), vec![1]);
    }

    #[test]
    fn bounds_are_offset_by_the_origin() {
        assert_eq!(square((10.0, 10.0), 5.0, (100, 200)), [105, 205, 115, 215]);
        assert_eq!(shifted((1.0, 2.0, 3.0, 4.0), (10, 20)), [11, 22, 14, 26]);
    }
}
