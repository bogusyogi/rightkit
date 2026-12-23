//! The [`native_view::Entry`](crate::native_view::Entry) of a Swift library that exports the pill C ABI.

/// Declares a `const` [`Entry`](crate::native_view::Entry) over the symbols a Swift library exports
/// under the host's prefixes (`<pill>_init`, `<splash>_show`, `<hub>_animate_from_pill`, ...), as
/// `RIGHTKIT_PILL_DEFINE_C_ABI` of RightKitSwift defines them.
#[macro_export]
macro_rules! swift_pill_entry {
    ($vis:vis const $name:ident, pill = $pill:literal, splash = $splash:literal, hub = $hub:literal $(,)?) => {
        $vis const $name: $crate::native_view::Entry = {
            unsafe extern "C" {
                #[link_name = concat!($pill, "_init")]
                fn init();
                #[link_name = concat!($pill, "_shutdown")]
                fn shutdown();
                #[link_name = concat!($pill, "_push_event")]
                fn push_event(kind: ::std::ffi::c_int, level: f64, cancellable: bool, label: *const ::std::ffi::c_char);
                #[link_name = concat!($pill, "_reveal")]
                fn reveal();
                #[link_name = concat!($pill, "_set_visible")]
                fn set_visible(visible: bool);
                #[link_name = concat!($pill, "_is_visible")]
                fn is_visible() -> bool;
                #[link_name = concat!($pill, "_refresh_action_sound_settings")]
                fn refresh_action_sound_settings();
                #[link_name = concat!($pill, "_splash_handoff_active")]
                fn splash_handoff_active() -> bool;
                #[link_name = concat!($pill, "_splash_handoff_force_complete")]
                fn splash_handoff_force_complete(generation: u64);
                #[link_name = concat!($pill, "_set_clipboard_items")]
                fn set_clipboard_items(items_json: *const ::std::ffi::c_char, mode: ::std::ffi::c_int, loaded: bool, generation: u64);
                #[link_name = concat!($pill, "_close_clipboard")]
                fn close_clipboard(generation: u64);
                #[link_name = concat!($pill, "_clipboard_visible")]
                fn clipboard_visible() -> bool;
                #[link_name = concat!($pill, "_set_hint")]
                fn set_hint(view: ::std::ffi::c_int);
                #[link_name = concat!($splash, "_show")]
                fn splash_show(generation: u64) -> bool;
                #[link_name = concat!($splash, "_dismiss")]
                fn splash_dismiss(generation: u64) -> bool;
                #[link_name = concat!($splash, "_fly_into_pill")]
                fn splash_fly_into_pill();
                #[link_name = concat!($hub, "_animate_from_pill")]
                fn hub_animate_from_pill(window: *mut ::std::ffi::c_void);
                #[link_name = concat!($hub, "_animate_to_pill")]
                fn hub_animate_to_pill(window: *mut ::std::ffi::c_void);
                #[link_name = concat!($pill, "_register_callbacks")]
                fn register_callbacks(callbacks: $crate::native_view::CallbackTable);
            }
            $crate::native_view::Entry {
                init,
                shutdown,
                push_event,
                reveal,
                set_visible,
                is_visible,
                refresh_action_sound_settings,
                splash_handoff_active,
                splash_handoff_force_complete,
                set_clipboard_items,
                close_clipboard,
                clipboard_visible,
                set_hint,
                splash_show,
                splash_dismiss,
                splash_fly_into_pill,
                hub_animate_from_pill,
                hub_animate_to_pill,
                register_callbacks,
            }
        };
    };
}

#[cfg(test)]
mod tests {
    use crate::native_view::CallbackTable;
    use std::ffi::{c_char, c_int, c_void};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SHOWN: AtomicU64 = AtomicU64::new(0);

    #[no_mangle]
    extern "C" fn rk_entry_test_pill_init() {}
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_shutdown() {}
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_push_event(
        _kind: c_int,
        _level: f64,
        _cancellable: bool,
        _label: *const c_char,
    ) {
    }
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_reveal() {}
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_set_visible(_visible: bool) {}
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_is_visible() -> bool {
        false
    }
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_refresh_action_sound_settings() {}
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_splash_handoff_active() -> bool {
        false
    }
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_splash_handoff_force_complete(_generation: u64) {}
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_set_clipboard_items(
        _items_json: *const c_char,
        _mode: c_int,
        _loaded: bool,
        _generation: u64,
    ) {
    }
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_close_clipboard(_generation: u64) {}
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_clipboard_visible() -> bool {
        false
    }
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_set_hint(_view: c_int) {}
    #[no_mangle]
    extern "C" fn rk_entry_test_splash_show(generation: u64) -> bool {
        SHOWN.store(generation, Ordering::SeqCst);
        true
    }
    #[no_mangle]
    extern "C" fn rk_entry_test_splash_dismiss(_generation: u64) -> bool {
        false
    }
    #[no_mangle]
    extern "C" fn rk_entry_test_splash_fly_into_pill() {}
    #[no_mangle]
    extern "C" fn rk_entry_test_hub_animate_from_pill(_window: *mut c_void) {}
    #[no_mangle]
    extern "C" fn rk_entry_test_hub_animate_to_pill(_window: *mut c_void) {}
    #[no_mangle]
    extern "C" fn rk_entry_test_pill_register_callbacks(_callbacks: CallbackTable) {}

    crate::swift_pill_entry!(
        const ENTRY,
        pill = "rk_entry_test_pill",
        splash = "rk_entry_test_splash",
        hub = "rk_entry_test_hub",
    );

    #[test]
    fn each_field_calls_the_symbol_named_by_its_prefix() {
        // SAFETY: the symbol is defined above with this signature.
        assert!(unsafe { (ENTRY.splash_show)(7) });
        assert_eq!(SHOWN.load(Ordering::SeqCst), 7);
    }
}
