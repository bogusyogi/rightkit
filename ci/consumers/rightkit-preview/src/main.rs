use std::path::Path;

use rightkit_preview::{parse_finishing, set_gain, MediaGrants};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    check(
        "gain is clamped",
        set_gain(4.0) == 1.0 && set_gain(f64::NAN) == 0.0,
    );
    check(
        "a reply without sources is refused",
        parse_finishing(&serde_json::json!({})).is_err(),
    );
    let record = std::env::temp_dir().join(format!("rightkit-preview-pk-{}", std::process::id()));
    let home = std::env::temp_dir().join("rightkit-preview-pk-projects");
    let grants = MediaGrants::new(record, &[], home, Box::new(|_| false));
    check(
        "a relative path is never admitted",
        grants.is_ok_and(|grants| !grants.admits(Path::new("relative"), true)),
    );
    println!("OK rightkit-preview 0.1.0 (registry consumer, public API)");
}
