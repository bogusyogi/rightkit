use rightkit_remote_gateway::browser_tools::{Control, Decision, Intent, decide};
use rightkit_remote_gateway::config::{GatewayConfig, config};
use rightkit_remote_gateway::{Origin, manifest, redact};

#[test]
fn the_manifest_lists_built_tools_and_refuses_unknown_ones() {
    let tools = manifest::tools();
    assert!(tools.len() > 20, "the bundled manifest is readable");
    assert!(manifest::require("chat_peers").is_ok());
    let err = manifest::require("no.such.tool").expect_err("unknown tools are refused");
    assert_eq!(err.code, "unknown_tool");
}

#[test]
fn origins_are_named_for_the_activity_record() {
    assert_eq!(Origin::Local.as_str(), "local");
    assert_eq!(Origin::Gateway.as_str(), "gateway");
    assert_eq!(Origin::default(), Origin::Local);
}

#[test]
fn the_default_configuration_is_product_neutral() {
    let defaults = GatewayConfig::default();
    assert_eq!(defaults.engine_service, "rightkit");
    assert_eq!(defaults.engine_executable, "rightkit-engine");
    assert!(defaults.protected_app_prefixes.is_empty());
    assert_eq!(config().default_label, "rightkit-cli");
}

#[test]
fn redaction_is_re_exported_from_the_approvals_crate() {
    let token = format!("gh{}{}", "p_", "c".repeat(36));
    let (clean, count) = redact::redact(&format!("a {token} b"));
    assert_eq!((clean.as_str(), count), ("a [redacted] b", 1));
}

/// The decision on typing `text` into an ordinary field of a web page.
fn typing(text: &str) -> Decision {
    let control = Control {
        name: "Notes",
        sensitive: false,
    };
    let intent = Intent::Fill {
        control: &control,
        text,
    };
    decide(&intent, || false)
}

#[test]
fn unspaced_government_ids_are_not_typed() {
    assert_eq!(typing("123456789"), Decision::SensitiveInput);
    assert_eq!(typing("234123412346"), Decision::SensitiveInput);
}

#[test]
fn a_meeting_time_is_typed() {
    assert_eq!(typing("Meeting at 10:30 on Friday"), Decision::Go);
}

/// Audit 022-3: Tab, then Space, pressed Send in the agent's browser with no question.
#[test]
fn a_space_outside_a_text_field_asks() {
    let press = |key, in_text_field| decide(&Intent::Press { key, in_text_field }, || false);
    for key in [" ", "Space", "Shift+Space", "Control+ "] {
        assert_eq!(press(key, false), Decision::Ask, "{key}");
        assert_eq!(press(key, true), Decision::Go, "{key}");
    }
    assert_eq!(press("Tab", false), Decision::Go);
    assert_eq!(press("Enter", true), Decision::Ask);
    assert_eq!(press("Alt+s", true), Decision::Ask);
    assert_eq!(press("Alt+Shift+s", false), Decision::Ask);
    for key in ["s", "Shift+a", "7", "+", "Delete", "Backspace"] {
        assert_eq!(press(key, false), Decision::Ask, "{key}");
        assert_eq!(press(key, true), Decision::Go, "{key}");
    }
    assert_eq!(press("ArrowDown", false), Decision::Go);
}

/// Audit 022-3: a click on "Empty Trash now" or "Move to Bin" was not asked.
#[test]
fn a_click_that_bins_or_empties_asks() {
    for name in ["Empty Trash now", "Move to Bin"] {
        let control = Control {
            name,
            sensitive: false,
        };
        let click = Intent::Click { control: &control };
        assert_eq!(decide(&click, || true), Decision::Ask, "{name}");
    }
}
