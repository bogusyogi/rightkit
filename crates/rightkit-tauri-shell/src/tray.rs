//! System tray / menu-bar extra with a dynamic menu.
//!
//! Mechanisms: host `os_shell/tray` (menu rebuilt from a snapshot, typed actions back to the
//! renderer, never a second authority), host `tray.rs` (state icons, left click opens the
//! app, Quit runs the ordered shutdown first). host's out-of-process macOS menu-bar helper
//! (a workaround for a Control Center identity bug) is an app packaging choice and stays in
//! host; this tray is the in-process item every other app uses.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::menu::MenuEntry;
use crate::{ShellState, EVENT_TRAY};

pub const TRAY_ID: &str = "rk-shell-tray";
pub const ID_SHOW: &str = "rk.tray.show";
pub const ID_QUIT: &str = "rk.tray.quit";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LeftClick {
    /// Left click toggles the main window (Windows/Linux convention).
    ToggleWindow,
    /// Left click opens the menu (macOS convention).
    ShowMenu,
    /// Left click reveals the main window and never hides it (a tray that only brings the app forward).
    Show,
    /// Left click opens no menu and touches no window: it only emits the `click` tray event, for an app
    /// that decides what a click does itself.
    Emit,
}

#[derive(Debug, Clone)]
pub struct TraySpec {
    pub tooltip: String,
    /// PNG bytes. `None` uses the app's default window icon.
    pub icon_png: Option<Vec<u8>>,
    /// Render the icon as a macOS template (monochrome, tinted by the system).
    pub template: bool,
    pub items: Vec<MenuEntry>,
    pub left_click: LeftClick,
    pub show_label: String,
    pub quit_label: String,
}

impl Default for TraySpec {
    fn default() -> Self {
        Self {
            tooltip: String::new(),
            icon_png: None,
            template: false,
            items: Vec::new(),
            left_click: if cfg!(target_os = "macos") {
                LeftClick::ShowMenu
            } else {
                LeftClick::ToggleWindow
            },
            show_label: "Show Window".into(),
            quit_label: "Quit".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayUpdate {
    pub tooltip: Option<String>,
    /// macOS menu-bar title text next to the icon.
    pub title: Option<String>,
    pub icon_png: Option<Vec<u8>>,
    pub items: Option<Vec<MenuEntry>>,
    /// A count to show: text beside the icon in the macOS menu bar, drawn on the icon elsewhere.
    /// Zero removes it. Only the shell's own tray shows it.
    pub count: Option<u32>,
}

/// The shell tray's icon without a count, and the count on it.
static COUNTED: Mutex<Option<(Image<'static>, u32)>> = Mutex::new(None);

/// Keep a new plain icon or count, and give the icon to show. `None` while the tray has no icon.
fn counted_icon(
    kept: &mut Option<(Image<'static>, u32)>,
    icon: Option<Image<'static>>,
    count: Option<u32>,
) -> Result<Option<Image<'static>>, String> {
    if let Some(icon) = icon {
        let count = kept.as_ref().map_or(0, |(_, count)| *count);
        *kept = Some((icon, count));
    }
    let Some((plain, shown)) = kept else {
        return Ok(None);
    };
    *shown = count.unwrap_or(*shown);
    if cfg!(target_os = "macos") {
        return Ok(Some(plain.clone()));
    }
    crate::count_badge::on_icon(plain, *shown).map(Some)
}

fn s<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Native rows for `entries` (items, checks and nested submenus). Each id passes through `native`
/// to become the id Tauri sees, and `ids` collects every `(native, logical)` pair in menu order.
fn native_rows(
    app: &AppHandle<Wry>,
    entries: &[MenuEntry],
    native: &dyn Fn(&str) -> String,
    ids: &mut Vec<(String, String)>,
) -> Result<Vec<Box<dyn IsMenuItem<Wry>>>, String> {
    let mut rows: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    for e in entries {
        match e {
            MenuEntry::Separator => {
                rows.push(Box::new(PredefinedMenuItem::separator(app).map_err(s)?))
            }
            MenuEntry::Item {
                id,
                label,
                accelerator,
                enabled,
            } => {
                let nid = native(id);
                rows.push(Box::new(
                    MenuItem::with_id(app, nid.clone(), label, *enabled, accelerator.as_deref())
                        .map_err(s)?,
                ));
                ids.push((nid, id.clone()));
            }
            MenuEntry::Check {
                id,
                label,
                accelerator,
                enabled,
                checked,
            } => {
                let nid = native(id);
                rows.push(Box::new(
                    CheckMenuItem::with_id(
                        app,
                        nid.clone(),
                        label,
                        *enabled,
                        *checked,
                        accelerator.as_deref(),
                    )
                    .map_err(s)?,
                ));
                ids.push((nid, id.clone()));
            }
            MenuEntry::Submenu { label, entries } => {
                let sub = SubmenuBuilder::new(app, label).build().map_err(s)?;
                for row in native_rows(app, entries, native, ids)? {
                    sub.append(row.as_ref()).map_err(s)?;
                }
                rows.push(Box::new(sub));
            }
        }
    }
    Ok(rows)
}

fn build_menu(
    app: &AppHandle<Wry>,
    spec_items: &[MenuEntry],
    show: &str,
    quit: &str,
) -> Result<(Menu<Wry>, HashSet<String>), String> {
    crate::menu::validate_entries(spec_items)?;
    let mut pairs = Vec::new();
    let rows = native_rows(app, spec_items, &|id| id.to_owned(), &mut pairs)?;
    let ids: HashSet<String> = pairs.into_iter().map(|(native, _)| native).collect();
    let menu = Menu::new(app).map_err(s)?;
    menu.append(&MenuItem::with_id(app, ID_SHOW, show, true, None::<&str>).map_err(s)?)
        .map_err(s)?;
    if !spec_items.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app).map_err(s)?)
            .map_err(s)?;
    }
    for row in rows {
        menu.append(row.as_ref()).map_err(s)?;
    }
    menu.append(&PredefinedMenuItem::separator(app).map_err(s)?)
        .map_err(s)?;
    menu.append(&MenuItem::with_id(app, ID_QUIT, quit, true, None::<&str>).map_err(s)?)
        .map_err(s)?;
    Ok((menu, ids))
}

pub struct TrayRuntime {
    pub icon: Mutex<Option<TrayIcon<Wry>>>,
    /// Ids of the items currently in the tray menu. Tauri delivers EVERY menu event (including the
    /// app menu's) to a tray's handler, so only these ids are tray actions.
    pub ids: Mutex<HashSet<String>>,
    pub show_label: String,
    pub quit_label: String,
}

/// The icon as it is, or as a macOS template (other systems have no templates).
fn with_icon(
    builder: TrayIconBuilder<Wry>,
    icon: Image<'_>,
    template: bool,
) -> TrayIconBuilder<Wry> {
    if template {
        builder.icon_templated(icon)
    } else {
        builder.icon(icon)
    }
}

pub fn install(
    app: &AppHandle<Wry>,
    spec: &TraySpec,
    main_label: &str,
) -> Result<TrayIcon<Wry>, String> {
    let (menu, ids) = build_menu(app, &spec.items, &spec.show_label, &spec.quit_label)?;
    let mut b = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(&spec.tooltip)
        .show_menu_on_left_click(spec.left_click == LeftClick::ShowMenu);
    let icon = match &spec.icon_png {
        Some(png) => Some(Image::from_bytes(png).map_err(s)?.to_owned()),
        None => app
            .default_window_icon()
            .map(|icon| icon.clone().to_owned()),
    };
    if let Some(icon) = icon {
        *COUNTED.lock().unwrap_or_else(|e| e.into_inner()) = Some((icon.clone(), 0));
        b = with_icon(b, icon, spec.template);
    }
    let main = main_label.to_owned();
    let left = spec.left_click;
    let tray = b
        .on_menu_event(|app, event| {
            let id = event.id.as_ref();
            match id {
                ID_SHOW => {
                    crate::windows::reveal_with(app, None, crate::lifecycle::RevealSource::Tray)
                }
                ID_QUIT => crate::lifecycle::request_quit(app, "tray"),
                other
                    if app.state::<ShellState>().tray.as_ref().is_some_and(|t| {
                        t.ids
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .contains(other)
                    }) =>
                {
                    let _ = app.emit(EVENT_TRAY, serde_json::json!({"kind": "menu", "id": other}));
                }
                _ => {}
            }
        })
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                let _ = app.emit(EVENT_TRAY, serde_json::json!({"kind": "click"}));
                if left == LeftClick::ToggleWindow {
                    crate::windows::toggle(app, &main);
                } else if left == LeftClick::Show {
                    crate::windows::reveal_with(app, None, crate::lifecycle::RevealSource::Tray);
                }
            }
        })
        .build(app)
        .map_err(s)?;
    // A hidden test session leaves nothing on the person's screen; its menu still answers.
    if crate::lifecycle::qa_hidden() {
        tray.set_visible(false).map_err(s)?;
    }
    if let Some(rt) = &app.state::<ShellState>().tray {
        *rt.ids.lock().unwrap_or_else(|e| e.into_inner()) = ids;
    }
    Ok(tray)
}

pub fn update(app: &AppHandle<Wry>, u: &TrayUpdate) -> Result<(), String> {
    let state = app.state::<ShellState>();
    let rt = state.tray.as_ref().ok_or("no tray installed")?;
    let guard = rt.icon.lock().unwrap_or_else(|e| e.into_inner());
    let tray = guard.as_ref().ok_or("tray not ready")?;
    if let Some(t) = &u.tooltip {
        tray.set_tooltip(Some(t.as_str())).map_err(s)?;
    }
    #[cfg(target_os = "macos")]
    if let Some(t) = &u.title {
        tray.set_title(Some(t.as_str())).map_err(s)?;
    }
    if u.icon_png.is_some() || (u.count.is_some() && !cfg!(target_os = "macos")) {
        let icon = match &u.icon_png {
            Some(png) => Some(Image::from_bytes(png).map_err(s)?.to_owned()),
            None => None,
        };
        let mut kept = COUNTED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(icon) = counted_icon(&mut kept, icon, u.count)? {
            tray.set_icon(Some(icon)).map_err(s)?;
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(count) = u.count {
        tray.set_title(crate::count_badge::label(count))
            .map_err(s)?;
    }
    if let Some(items) = &u.items {
        let (menu, ids) = build_menu(app, items, &rt.show_label, &rt.quit_label)?;
        tray.set_menu(Some(menu)).map_err(s)?;
        *rt.ids.lock().unwrap_or_else(|e| e.into_inner()) = ids;
    }
    Ok(())
}

/// Options for an independently owned tray. Existing `install` & `TraySpec` are unchanged.
#[derive(Debug, Clone)]
pub struct TrayOptions {
    pub id: String,
    /// Include shell Show/Quit actions. `false` uses exactly `TraySpec::items`.
    pub standard_items: bool,
}

impl Default for TrayOptions {
    fn default() -> Self {
        Self {
            id: TRAY_ID.into(),
            standard_items: true,
        }
    }
}

impl TrayOptions {
    pub fn custom_only(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            standard_items: false,
        }
    }

    /// Resolve visible rows & reject ambiguous ids before allocating native resources.
    pub fn menu_items(&self, spec: &TraySpec) -> Result<Vec<MenuEntry>, String> {
        if self.id.is_empty() {
            return Err("tray id must not be empty".into());
        }
        crate::menu::validate_entries(&spec.items)?;
        let mut ids = HashSet::new();
        for id in crate::menu::entry_ids(&spec.items) {
            if id.is_empty() || !ids.insert(id.clone()) {
                return Err(format!("empty or duplicate tray item id: {id:?}"));
            }
            if self.standard_items && matches!(id.as_str(), ID_SHOW | ID_QUIT) {
                return Err(format!("reserved tray item id: {id}"));
            }
        }
        if !self.standard_items {
            return Ok(spec.items.clone());
        }
        let item = |id: &str, label: &str| MenuEntry::Item {
            id: id.into(),
            label: label.into(),
            accelerator: None,
            enabled: true,
        };
        let mut rows = vec![item(ID_SHOW, &spec.show_label)];
        if !spec.items.is_empty() {
            rows.push(MenuEntry::Separator);
        }
        rows.extend(spec.items.clone());
        rows.push(MenuEntry::Separator);
        rows.push(item(ID_QUIT, &spec.quit_label));
        Ok(rows)
    }

    // Tauri broadcasts menu events to all trays. Namespace native ids even when logical
    // ids match across trays, and keep these distinct from legacy shell menu ids.
    fn native_id(&self, logical: &str) -> String {
        format!("rk.tray.{}:{}:{}", self.id.len(), self.id, logical)
    }
}

pub type TrayMenuCallback = Arc<dyn Fn(&AppHandle<Wry>, &str) + Send + Sync>;

/// Retain this handle to update one tray; ids & callbacks never use the shell's primary tray.
pub struct TrayHandle {
    icon: TrayIcon<Wry>,
    options: TrayOptions,
    spec: Mutex<TraySpec>,
    ids: Arc<Mutex<std::collections::HashMap<String, String>>>,
}

fn independent_menu(
    app: &AppHandle<Wry>,
    spec: &TraySpec,
    options: &TrayOptions,
) -> Result<(Menu<Wry>, std::collections::HashMap<String, String>), String> {
    let rows = options.menu_items(spec)?;
    let mut pairs = Vec::new();
    let native = native_rows(app, &rows, &|id| options.native_id(id), &mut pairs)?;
    let menu = Menu::new(app).map_err(s)?;
    for row in native {
        menu.append(row.as_ref()).map_err(s)?;
    }
    Ok((menu, pairs.into_iter().collect()))
}

impl TrayHandle {
    pub fn id(&self) -> &str {
        &self.options.id
    }
    pub fn icon(&self) -> &TrayIcon<Wry> {
        &self.icon
    }

    /// Rebuild just this tray's menu. Custom-only mode & logical ids survive updates.
    pub fn update(&self, app: &AppHandle<Wry>, update: &TrayUpdate) -> Result<(), String> {
        let mut spec = self.spec.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(items) = &update.items {
            let mut next = spec.clone();
            next.items = items.clone();
            let (menu, ids) = independent_menu(app, &next, &self.options)?;
            self.icon.set_menu(Some(menu)).map_err(s)?;
            *self.ids.lock().unwrap_or_else(|e| e.into_inner()) = ids;
            *spec = next;
        }
        if let Some(tooltip) = &update.tooltip {
            self.icon.set_tooltip(Some(tooltip.as_str())).map_err(s)?;
        }
        #[cfg(target_os = "macos")]
        if let Some(title) = &update.title {
            self.icon.set_title(Some(title.as_str())).map_err(s)?;
        }
        if let Some(png) = &update.icon_png {
            self.icon
                .set_icon(Some(Image::from_bytes(png).map_err(s)?.to_owned()))
                .map_err(s)?;
        }
        Ok(())
    }
}

/// Install an additional tray without replacing the shell tray. Menu events retain logical
/// `id` & add `trayId`; `on_menu` also handles native actions without a renderer subscription.
/// Call during setup/on the main thread. A duplicate tray id returns an error.
pub fn install_with_options(
    app: &AppHandle<Wry>,
    spec: &TraySpec,
    main_label: &str,
    options: TrayOptions,
    on_menu: Option<TrayMenuCallback>,
) -> Result<TrayHandle, String> {
    if app.tray_by_id(&options.id).is_some() {
        return Err(format!("tray already installed: {}", options.id));
    }
    let (menu, initial_ids) = independent_menu(app, spec, &options)?;
    let ids = Arc::new(Mutex::new(initial_ids));
    let routed_ids = ids.clone();
    let tray_id = options.id.clone();
    let click_id = options.id.clone();
    let standard = options.standard_items;
    let left = spec.left_click;
    let main = main_label.to_owned();
    let mut builder = TrayIconBuilder::with_id(options.id.clone())
        .menu(&menu)
        .tooltip(&spec.tooltip)
        .show_menu_on_left_click(left == LeftClick::ShowMenu);
    if let Some(png) = &spec.icon_png {
        builder = with_icon(
            builder,
            Image::from_bytes(png).map_err(s)?.to_owned(),
            spec.template,
        );
    } else if let Some(icon) = app.default_window_icon() {
        builder = with_icon(builder, icon.clone(), spec.template);
    }
    let icon = builder
        .on_menu_event(move |app, event| {
            let logical = routed_ids
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(event.id.as_ref())
                .cloned();
            if let Some(id) = logical {
                match id.as_str() {
                    ID_SHOW if standard => {
                        crate::windows::reveal_with(app, None, crate::lifecycle::RevealSource::Tray)
                    }
                    ID_QUIT if standard => crate::lifecycle::request_quit(app, "tray"),
                    _ => {
                        if let Some(callback) = &on_menu {
                            callback(app, &id);
                        }
                        let _ = app.emit(
                            EVENT_TRAY,
                            serde_json::json!({"kind": "menu", "id": id, "trayId": tray_id}),
                        );
                    }
                }
            }
        })
        .on_tray_icon_event(move |tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let app = tray.app_handle();
                let _ = app.emit(
                    EVENT_TRAY,
                    serde_json::json!({"kind": "click", "trayId": click_id}),
                );
                if left == LeftClick::ToggleWindow {
                    crate::windows::toggle(app, &main);
                } else if left == LeftClick::Show {
                    crate::windows::reveal_with(app, None, crate::lifecycle::RevealSource::Tray);
                }
            }
        })
        .build(app)
        .map_err(s)?;
    Ok(TrayHandle {
        icon,
        options,
        spec: Mutex::new(spec.clone()),
        ids,
    })
}

#[cfg(test)]
mod independent_tests {
    use super::*;

    #[test]
    fn native_ids_are_unambiguous_and_separate_from_legacy_ids() {
        let a = TrayOptions::custom_only("x:y");
        let b = TrayOptions::custom_only("x");
        assert_ne!(a.native_id("z"), b.native_id("y:z"));
        assert_ne!(a.native_id(ID_SHOW), ID_SHOW);
        assert_eq!(a.native_id("stop"), a.native_id("stop"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::{MenuEntry, MAX_SUBMENU_DEPTH};

    /// `levels` submenus wrapped around one leaf item.
    fn nested(levels: usize) -> Vec<MenuEntry> {
        let mut e = vec![MenuEntry::item("leaf", "Leaf")];
        for i in 0..levels {
            e = vec![MenuEntry::submenu(&format!("s{i}"), e)];
        }
        e
    }

    #[test]
    fn tray_menus_accept_check_items_and_submenus_and_validate_nested_ids() {
        let spec = TraySpec {
            items: vec![
                MenuEntry::check("mute", "Mute", true),
                MenuEntry::submenu(
                    "Sounds",
                    vec![MenuEntry::item("chime", "Chime"), MenuEntry::Separator],
                ),
            ],
            ..Default::default()
        };
        let rows = TrayOptions::default().menu_items(&spec).unwrap();
        assert_eq!(
            rows.len(),
            spec.items.len() + 4,
            "show, sep, items, sep, quit"
        );
        assert_eq!(
            TrayOptions::custom_only("t").menu_items(&spec).unwrap(),
            spec.items
        );

        // A nested duplicate or reserved id is caught like a flat one.
        let dup = TraySpec {
            items: vec![
                MenuEntry::item("chime", "Chime"),
                MenuEntry::submenu("Sounds", vec![MenuEntry::check("chime", "Again", false)]),
            ],
            ..Default::default()
        };
        assert!(TrayOptions::default().menu_items(&dup).is_err());
        let reserved = TraySpec {
            items: vec![MenuEntry::submenu(
                "Sounds",
                vec![MenuEntry::item(ID_SHOW, "Mine")],
            )],
            ..Default::default()
        };
        assert!(TrayOptions::default().menu_items(&reserved).is_err());
        assert!(TrayOptions::custom_only("t").menu_items(&reserved).is_ok());
        // And the depth limit applies to tray menus too.
        let deep = TraySpec {
            items: nested(MAX_SUBMENU_DEPTH + 1),
            ..Default::default()
        };
        assert!(TrayOptions::default().menu_items(&deep).is_err());
    }

    #[test]
    fn custom_only_is_exact_even_for_shell_action_names() {
        let spec = TraySpec {
            items: vec![
                MenuEntry::item(ID_SHOW, "Own action"),
                MenuEntry::Separator,
                MenuEntry::item("stop", "Stop demo"),
            ],
            ..Default::default()
        };
        let options = TrayOptions::custom_only("cutright-demo");
        assert_eq!(options.menu_items(&spec).unwrap(), spec.items);
        assert!(options.menu_items(&TraySpec::default()).unwrap().is_empty());
    }

    #[test]
    fn ids_are_validated_and_independent_specs_do_not_share_rows() {
        let mut spec = TraySpec {
            items: vec![MenuEntry::item("stop", "Stop")],
            ..Default::default()
        };
        let first = TrayOptions::custom_only("one");
        let second = TrayOptions::custom_only("two");
        assert_eq!(
            first.menu_items(&spec).unwrap(),
            second.menu_items(&spec).unwrap()
        );
        spec.items.push(MenuEntry::item("stop", "Again"));
        assert!(first.menu_items(&spec).is_err());
        assert!(TrayOptions::custom_only("")
            .menu_items(&TraySpec::default())
            .is_err());
        assert!(TrayOptions::default()
            .menu_items(&TraySpec {
                items: vec![MenuEntry::item(ID_QUIT, "Quit")],
                ..Default::default()
            })
            .is_err());
    }
}

#[cfg(all(test, not(target_os = "macos")))]
mod count_tests {
    use super::*;

    #[test]
    fn the_count_stays_over_a_new_icon_and_zero_brings_the_plain_icon_back() {
        let plain = |shade: u8| Image::new_owned(vec![shade; 32 * 32 * 4], 32, 32);
        let mut kept = None;
        assert!(counted_icon(&mut kept, None, Some(3)).unwrap().is_none());
        let first = counted_icon(&mut kept, Some(plain(9)), None)
            .unwrap()
            .unwrap();
        assert_eq!(first.rgba(), plain(9).rgba());
        let three = counted_icon(&mut kept, None, Some(3)).unwrap().unwrap();
        assert_ne!(three.rgba(), plain(9).rgba());
        let other = counted_icon(&mut kept, Some(plain(200)), None)
            .unwrap()
            .unwrap();
        assert_ne!(other.rgba(), plain(200).rgba());
        let none = counted_icon(&mut kept, None, Some(0)).unwrap().unwrap();
        assert_eq!(none.rgba(), plain(200).rgba());
    }
}
