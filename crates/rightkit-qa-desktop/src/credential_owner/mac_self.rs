use super::MacAppIdentity;
use std::ffi::c_void;
use std::ptr::{null, null_mut};

type OSStatus = i32;
/// `kCFStringEncodingUTF8`.
const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecCodeCopySelf(flags: u32, out: *mut *mut c_void) -> OSStatus;
    fn SecRequirementCreateWithString(
        text: *const c_void,
        flags: u32,
        out: *mut *mut c_void,
    ) -> OSStatus;
    fn SecCodeCheckValidity(code: *mut c_void, flags: u32, requirement: *mut c_void) -> OSStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        is_external: u8,
    ) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

/// The Developer ID requirement of rightkit-daemon 0.9.1 (`mac_developer_id_requirement`).
/// The team and identifier are validated by `valid_mac_identity` before they reach here.
fn requirement_text(app: &MacAppIdentity) -> String {
    format!(
        "anchor apple generic and certificate leaf[subject.OU] = \"{}\" \
         and identifier \"{}\" \
         and certificate 1[field.1.2.840.113635.100.6.2.6] \
         and certificate leaf[field.1.2.840.113635.100.6.1.13]",
        app.team_id, app.identifier
    )
}

/// `Ok` only when the running process satisfies the requirement; every other outcome is `Err`.
pub(super) fn verify_self(app: &MacAppIdentity) -> Result<(), ()> {
    let text = requirement_text(app);
    // SAFETY: every pointer passed is either a live buffer for the call's duration or an
    // out-pointer to a local; each Core Foundation object created here is released exactly
    // once on every path.
    unsafe {
        let cf_text = CFStringCreateWithBytes(
            null(),
            text.as_ptr(),
            text.len() as isize,
            CF_STRING_ENCODING_UTF8,
            0,
        );
        if cf_text.is_null() {
            return Err(());
        }
        let mut requirement: *mut c_void = null_mut();
        let status = SecRequirementCreateWithString(cf_text, 0, &mut requirement);
        CFRelease(cf_text);
        if status != 0 || requirement.is_null() {
            return Err(());
        }
        let mut code: *mut c_void = null_mut();
        let status = SecCodeCopySelf(0, &mut code);
        let valid =
            status == 0 && !code.is_null() && SecCodeCheckValidity(code, 0, requirement) == 0;
        if !code.is_null() {
            CFRelease(code as *const c_void);
        }
        CFRelease(requirement as *const c_void);
        if valid {
            Ok(())
        } else {
            Err(())
        }
    }
}
