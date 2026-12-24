// rightkit-notch-settings 0.1.0 consumed by exact registry pin (`=0.1.0`), outside the workspace.
// Pure rules only: no settings file, registry, network or window is touched.

#[cfg(windows)]
fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

#[cfg(windows)]
fn main() {
    use rightkit_notch_settings::{
        ask_target_of, clamp_cadence, is_display_id, Anchor, NotchSize, CADENCE_MAX, CADENCE_MIN,
    };

    check("cadence has a floor", clamp_cadence(-1) == CADENCE_MIN);
    check("cadence has a ceiling", clamp_cadence(1_000) == CADENCE_MAX);
    check(
        "a stored corner parses",
        Anchor::parse("top-left") == Some(Anchor::TopLeft),
    );
    check(
        "an unknown corner is refused",
        Anchor::parse("middle").is_none(),
    );
    check("a size round-trips", NotchSize::Large.as_str() == "large");
    check(
        "a display device id is accepted",
        is_display_id(r"\\.\DISPLAY1"),
    );
    check("other text is not a display id", !is_display_id("DISPLAY1"));
    check(
        "nothing stored is the default",
        ask_target_of("", "off") == "off",
    );
    check(
        "an unknown target is off",
        ask_target_of("elsewhere", "chatgpt") == "off",
    );

    println!("OK rightkit-notch-settings 0.1.0 (registry consumer, public API)");
}

#[cfg(not(windows))]
fn main() {
    println!("OK rightkit-notch-settings 0.1.0 is empty off Windows");
}
