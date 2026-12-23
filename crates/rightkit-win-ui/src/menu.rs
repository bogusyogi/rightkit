//! A popup menu built from plain entries and tracked for one choice.

use crate::diag;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
};
use windows::core::PCWSTR;

/// One line of a menu. An entry with children is a submenu.
pub struct Entry {
    pub id: u32,
    pub label: String,
    pub checked: bool,
    pub disabled: bool,
    pub separator: bool,
    pub children: Vec<Entry>,
}

impl Entry {
    pub fn line(id: u32, label: impl Into<String>) -> Entry {
        Entry {
            id,
            label: label.into(),
            checked: false,
            disabled: false,
            separator: false,
            children: Vec::new(),
        }
    }

    pub fn rule() -> Entry {
        Entry {
            separator: true,
            ..Entry::line(0, "")
        }
    }
}

fn check(op: &str, result: windows::core::Result<()>) {
    if let Err(error) = result {
        diag::win32_error(op, &error, "");
    }
}

fn build(entries: &[Entry]) -> Option<HMENU> {
    // SAFETY: plain menu calls; every text is NUL-terminated and outlives its call. A submenu
    // belongs to its parent, which destroys it with itself.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for entry in entries {
            if entry.separator {
                check(
                    "AppendMenuW",
                    AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
                );
                continue;
            }
            let text: Vec<u16> = entry
                .label
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut flags = MENU_ITEM_FLAGS(0);
            if entry.checked {
                flags |= MF_CHECKED;
            }
            if entry.disabled {
                flags |= MF_GRAYED;
            }
            if entry.children.is_empty() {
                check(
                    "AppendMenuW",
                    AppendMenuW(menu, flags, entry.id as usize, PCWSTR(text.as_ptr())),
                );
            } else if let Some(sub) = build(&entry.children) {
                check(
                    "AppendMenuW",
                    AppendMenuW(
                        menu,
                        flags | MF_POPUP,
                        sub.0 as usize,
                        PCWSTR(text.as_ptr()),
                    ),
                );
            }
        }
        Some(menu)
    }
}

/// Shows the menu at the screen point `at` and waits for a choice: the chosen entry's id, or
/// 0 for none. `owner` is a window of the calling thread.
pub fn track(entries: &[Entry], owner: HWND, at: (i32, i32)) -> u32 {
    if entries.is_empty() {
        return 0;
    }
    let Some(menu) = build(entries) else {
        return 0;
    };
    // SAFETY: the menu is ours; the window is the caller's thread's. The call returns the chosen
    // command because of TPM_RETURNCMD, and the menu is destroyed after.
    unsafe {
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            at.0,
            at.1,
            None,
            owner,
            None,
        )
        .0 as u32;
        check("DestroyMenu", DestroyMenu(menu));
        command
    }
}
