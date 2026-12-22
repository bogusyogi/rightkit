//! The precondition of a call that hands an `NSWindow` to a native view: on the AppKit main
//! thread, with a window that exists.

use std::ffi::{c_int, c_void};
use std::fmt::Display;

unsafe extern "C" {
    fn pthread_main_np() -> c_int;
}

fn on_main_thread() -> bool {
    // SAFETY: `pthread_main_np` is a libSystem function with no argument and no precondition.
    unsafe { pthread_main_np() != 0 }
}

fn checked<E: Display>(
    on_main: bool,
    pointer: Result<*mut c_void, E>,
) -> Result<*mut c_void, String> {
    if !on_main {
        return Err("hub morph called off the AppKit main thread".to_string());
    }
    let pointer = pointer.map_err(|error| error.to_string())?;
    if pointer.is_null() {
        return Err("null hub NSWindow".to_string());
    }
    Ok(pointer)
}

/// The window pointer the host's toolkit returned, refused when the caller is off the main thread,
/// the toolkit failed or the pointer is null.
pub fn main_thread_window<E: Display>(
    pointer: Result<*mut c_void, E>,
) -> Result<*mut c_void, String> {
    checked(on_main_thread(), pointer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_off_main_failed_and_null() {
        let window = std::ptr::without_provenance_mut::<c_void>(8);
        assert!(checked::<String>(false, Ok(window)).is_err());
        assert_eq!(checked(true, Err("gone")), Err("gone".to_string()));
        assert!(checked::<String>(true, Ok(std::ptr::null_mut())).is_err());
        assert_eq!(checked::<String>(true, Ok(window)), Ok(window));
    }
}
