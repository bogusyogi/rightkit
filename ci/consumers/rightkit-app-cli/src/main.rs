use rightkit_app_cli::args::{duration_secs, BadDuration};
use rightkit_app_cli::devices::choose;
use rightkit_app_cli::text::{age_text, bytes, decimal_bytes, escape, signed_bytes};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    check(
        "a control character is spelled out",
        escape("a\u{1b}b") == "a\\x1bb",
    );
    check(
        "a direction override is spelled out",
        escape("\u{202e}") == "\\u{202e}",
    );
    check("binary units", bytes(1536) == "1.5 KiB");
    check("decimal units", decimal_bytes(1500) == "1.5 KB");
    check("a change keeps its sign", signed_bytes(-2) == "-2 B");
    check("an age in minutes", age_text(120) == "2 min");
    check("a duration with a unit", duration_secs("2h") == Ok(7200));
    check(
        "an unknown unit is refused",
        duration_secs("2w") == Err(BadDuration::Unit),
    );
    let devices = [("Desk".to_string(), "id-1".to_string())];
    check(
        "a device is picked by part of its name",
        choose(&devices, "des", "none") == Ok(0),
    );
    check(
        "an empty list gives the host's words",
        choose(&[], "des", "none") == Err("none".to_string()),
    );
    println!("OK rightkit-app-cli 0.1.0 (registry consumer, public API)");
}
