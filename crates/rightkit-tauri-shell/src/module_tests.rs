use super::*;
use tauri::plugin::Plugin;

// ---------------------------------------------------------------------------------------------
// Stream observer
// ---------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------
// Setup recovery
// ---------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------
// Modular install
// ---------------------------------------------------------------------------------------------

#[test]
fn opting_out_js_hardening_drops_the_injected_script() {
    let full = ShellPlugin::builder()
        .shell(Shell::builder("test-modular").build())
        .build();
    assert!(full.initialization_script_2().is_some());

    let no_js = ShellPlugin::builder()
        .shell(Shell::builder("test-modular").build())
        .without(Module::JsHardening)
        .build();
    assert_eq!(no_js.name(), "rightkit-shell");
    // Other init scripts (titlebar, platform) may still be set; the DOM hardening must not be.
    assert!(no_js
        .initialization_script_2()
        .is_none_or(|s| !s.script.contains("root.__rkShell")));

    let state_only = ShellPlugin::builder()
        .shell(Shell::builder("test-modular").build())
        .install_state_only();
    assert_eq!(state_only.name(), "rightkit-shell");
    assert!(state_only
        .initialization_script_2()
        .is_none_or(|s| !s.script.contains("root.__rkShell")));
}

#[test]
#[should_panic(expected = "needs .shell")]
fn a_modular_install_without_a_shell_config_is_a_startup_error() {
    let _ = ShellPlugin::builder().build();
}

// ---------------------------------------------------------------------------------------------
// The broker as a plain library type
// ---------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------
// Traffic lights without the shell plugin
// ---------------------------------------------------------------------------------------------
