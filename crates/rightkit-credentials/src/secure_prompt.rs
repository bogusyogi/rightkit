//! A native system prompt that collects a login's or a card's secret fields without the secret
//! ever passing through a web view: the caller opens the system's own credential dialog and moves
//! the typed values straight into its secure store. Nothing here logs, stores or returns the value
//! anywhere else, and the dialog's buffers are overwritten as soon as they are read.
//!
//! Windows: `CredUIPromptForCredentialsW` (credui.dll) with generic credentials, no certificates and
//! nothing persisted: two boxes, a visible one and a masked one. [`ask_locked`] fills the visible box
//! with a name the caller chose and locks it (`CREDUI_FLAGS_KEEP_USERNAME`), so the owner is never
//! asked to type a meaningless word there. Raw declarations, so no `windows` crate version is added.
//! Other systems answer an error: apps there ask with a native secure field.

use std::sync::OnceLock;

use zeroize::Zeroizing;

/// The error [`ask`] returns where the system has no prompt, as the host set it.
#[cfg_attr(windows, allow(dead_code))]
static UNSUPPORTED: OnceLock<String> = OnceLock::new();

/// Set the error [`ask`] returns on a system with no native prompt (anything but Windows), for a host
/// whose own wording points the user at what it does there. Only the first call takes effect; returns
/// `false` otherwise. Without it the error is this crate's generic one.
pub fn set_unsupported_message(message: impl Into<String>) -> bool {
    UNSUPPORTED.set(message.into()).is_ok()
}

/// What the dialog collected: the visible box and the masked box (wiped on drop).
pub struct Entered {
    /// The visible box (for example a user name or a card holder).
    pub visible: String,
    /// The masked box, overwritten in memory when dropped.
    pub masked: Zeroizing<String>,
}

impl std::fmt::Debug for Entered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entered")
            .field("visible", &self.visible)
            .finish_non_exhaustive()
    }
}

/// Open the system credential dialog titled `caption` with `message`; `target` names what the
/// entry is for (shown by the system, never persisted). `Ok(None)` when the user cancels.
pub fn ask(target: &str, caption: &str, message: &str) -> Result<Option<Entered>, String> {
    prompt(target, caption, message, None)
}

/// [`ask`] with the visible box filled with `fixed_name` and locked: the owner cannot change it,
/// and [`Entered::visible`] comes back as that name. For a prompt whose first box carries a
/// meaning the caller already knows (the site a one-time code is for), so nothing is typed there.
///
/// Windows: the same `CredUIPromptForCredentialsW` call as [`ask`], with `CREDUI_FLAGS_KEEP_USERNAME`
/// (`0x0010_0000`, `1048576` in the `windows` crate) added to the flags and `fixed_name` copied into
/// the user buffer before the call. The Windows SDK's `wincred.h` documents the flag as "don't allow
/// the user to change the supplied username". `fixed_name` must not be empty, hold a NUL or a control
/// character, or be longer than 513 UTF-16 units (`CREDUI_MAX_USERNAME_LENGTH`); an unfit name is an
/// `Err` before any dialog opens. Other systems answer the same error as [`ask`].
pub fn ask_locked(
    target: &str,
    caption: &str,
    message: &str,
    fixed_name: &str,
) -> Result<Option<Entered>, String> {
    prompt(target, caption, message, Some(fixed_name))
}

#[cfg(windows)]
fn prompt(
    target: &str,
    caption: &str,
    message: &str,
    fixed_name: Option<&str>,
) -> Result<Option<Entered>, String> {
    use std::ffi::c_void;
    use std::ptr::{null_mut, write_volatile};

    #[repr(C)]
    struct CredUiInfo {
        size: u32,
        parent: *mut c_void,
        message: *const u16,
        caption: *const u16,
        banner: *mut c_void,
    }

    #[link(name = "credui")]
    unsafe extern "system" {
        fn CredUIPromptForCredentialsW(
            info: *const CredUiInfo,
            target: *const u16,
            reserved: *mut c_void,
            auth_error: u32,
            user: *mut u16,
            user_len: u32,
            pass: *mut u16,
            pass_len: u32,
            save: *mut i32,
            flags: u32,
        ) -> u32;
    }

    // CREDUI_FLAGS_DO_NOT_PERSIST | EXCLUDE_CERTIFICATES | ALWAYS_SHOW_UI | GENERIC_CREDENTIALS
    const FLAGS: u32 = 0x2 | 0x8 | 0x80 | 0x40000;
    // CREDUI_FLAGS_KEEP_USERNAME: wincred.h, "don't allow the user to change the supplied username".
    const KEEP_USERNAME: u32 = 0x100000;
    const ERROR_CANCELLED: u32 = 1223;
    // CREDUI_MAX_USERNAME_LENGTH + 1 and CREDUI_MAX_PASSWORD_LENGTH + 1, in UTF-16 units.
    const USER_UNITS: usize = 514;
    const PASS_UNITS: usize = 257;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    fn wipe(buffer: &mut [u16]) {
        for unit in buffer.iter_mut() {
            // SAFETY: a valid, exclusive element; volatile so the overwrite is not optimised away.
            unsafe { write_volatile(unit, 0) };
        }
    }
    fn read(buffer: &[u16]) -> String {
        let end = buffer.iter().position(|u| *u == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    }

    let message = wide(message);
    let caption = wide(caption);
    let target = wide(target);
    let info = CredUiInfo {
        size: std::mem::size_of::<CredUiInfo>() as u32,
        parent: null_mut(),
        message: message.as_ptr(),
        caption: caption.as_ptr(),
        banner: null_mut(),
    };
    let mut user = vec![0u16; USER_UNITS];
    let mut pass = vec![0u16; PASS_UNITS];
    let mut flags = FLAGS;
    if let Some(name) = fixed_name {
        const BAD_NAME: &str =
            "The prompt's fixed name is empty, too long or has a control character.";
        let units: Vec<u16> = name.encode_utf16().collect();
        let fits = !units.is_empty()
            && units.len() < USER_UNITS
            && !name.chars().any(char::is_control);
        if !fits {
            return Err(BAD_NAME.to_string());
        }
        user[..units.len()].copy_from_slice(&units);
        flags |= KEEP_USERNAME;
    }
    // SAFETY: every pointer is valid for the call (NUL-terminated strings, buffers of the sizes
    // passed); `save` is null because no save box is requested.
    let code = unsafe {
        CredUIPromptForCredentialsW(
            &info,
            target.as_ptr(),
            null_mut(),
            0,
            user.as_mut_ptr(),
            USER_UNITS as u32,
            pass.as_mut_ptr(),
            PASS_UNITS as u32,
            null_mut(),
            flags,
        )
    };
    let out = match code {
        0 => Ok(Some(Entered {
            visible: read(&user),
            masked: Zeroizing::new(read(&pass)),
        })),
        ERROR_CANCELLED => Ok(None),
        other => Err(format!("The system prompt could not open (code {other}).")),
    };
    wipe(&mut user);
    wipe(&mut pass);
    out
}

/// The system credential dialog (unsupported on this system).
#[cfg(not(windows))]
fn prompt(
    _target: &str,
    _caption: &str,
    _message: &str,
    _fixed_name: Option<&str>,
) -> Result<Option<Entered>, String> {
    Err(UNSUPPORTED.get().cloned().unwrap_or_else(|| {
        "No native secret prompt on this system: ask with the platform's own secure field (for example a SwiftUI `SecureField`).".to_string()
    }))
}
