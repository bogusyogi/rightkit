//! Keeps the process's multithreaded apartment open once a Windows Runtime call has been made.
//!
//! The `windows` crate caches each class's factory for the life of the process. Each call here runs on its own short
//! thread, so without this the apartment closes when that thread ends, Windows unloads the class's library, and the next
//! call goes through the cached factory into unmapped memory (an access violation that ends the process).

use std::sync::OnceLock;

use ::windows::Win32::System::Com::CoIncrementMTAUsage;

/// `false` when Windows refuses: the caller must then make no Windows Runtime call.
pub(crate) fn keep_apartment() -> bool {
    static KEPT: OnceLock<bool> = OnceLock::new();
    // SAFETY: takes no input. The returned cookie is dropped without `CoDecrementMTAUsage`: the apartment stays for good.
    *KEPT.get_or_init(|| unsafe { CoIncrementMTAUsage() }.is_ok())
}
