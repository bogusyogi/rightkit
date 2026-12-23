//! The [`NativeObserver`](crate::transcript_host::NativeObserver) of a Swift library that exports the
//! CloudKit wake observer's C symbols.

/// Declares a unit struct that implements
/// [`NativeObserver`](crate::transcript_host::NativeObserver) over `<prefix>_set_observer`,
/// `<prefix>_set_enabled` and `<prefix>_invalidate_subscription`.
#[macro_export]
#[cfg(feature = "transcript-host")]
macro_rules! swift_native_observer {
    ($vis:vis struct $name:ident, prefix = $prefix:literal $(,)?) => {
        $vis struct $name;

        const _: () = {
            unsafe extern "C" {
                #[link_name = concat!($prefix, "_set_observer")]
                fn set_observer(callback: extern "C" fn(i32));
                #[link_name = concat!($prefix, "_set_enabled")]
                fn set_enabled(enabled: i32);
                #[link_name = concat!($prefix, "_invalidate_subscription")]
                fn invalidate_subscription();
            }

            impl $crate::transcript_host::NativeObserver for $name {
                fn install(&self, callback: extern "C" fn(i32)) {
                    // SAFETY: the linked Swift library defines the symbol with this signature; it
                    // stores the `'static` function pointer and takes no other argument.
                    unsafe { set_observer(callback) };
                }

                fn set_enabled(&self, enabled: bool) {
                    // SAFETY: the linked Swift library defines the symbol with this signature and
                    // takes a plain integer by value.
                    unsafe { set_enabled(i32::from(enabled)) };
                }

                fn invalidate_subscription(&self) {
                    // SAFETY: the linked Swift library defines the symbol and it takes no argument.
                    unsafe { invalidate_subscription() };
                }
            }
        };
    };
}

#[cfg(test)]
mod tests {
    #![cfg(feature = "transcript-host")]

    use crate::transcript_host::NativeObserver;
    use std::sync::atomic::{AtomicI32, Ordering};

    static ENABLED: AtomicI32 = AtomicI32::new(-1);

    #[no_mangle]
    extern "C" fn rk_observer_test_set_observer(_callback: extern "C" fn(i32)) {}
    #[no_mangle]
    extern "C" fn rk_observer_test_set_enabled(enabled: i32) {
        ENABLED.store(enabled, Ordering::SeqCst);
    }
    #[no_mangle]
    extern "C" fn rk_observer_test_invalidate_subscription() {}

    crate::swift_native_observer!(struct Observer, prefix = "rk_observer_test");

    #[test]
    fn consent_reaches_the_symbol_named_by_the_prefix() {
        Observer.set_enabled(true);
        assert_eq!(ENABLED.load(Ordering::SeqCst), 1);
    }
}
