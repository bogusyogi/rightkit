use rightkit_research_digest::protocol::{DigestEntry, DigestEntryInput, DigestSlot};
use serde_json::json;

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let unsourced = json!({
        "entry_id": "e1",
        "topic": "topic",
        "finding": "finding",
        "fetched_on": "2026-12-24",
        "platform": "instagram",
        "format": "reel"
    });
    check(
        "an entry without a source reaches the rules, which name it",
        matches!(
            serde_json::from_value::<DigestEntryInput>(unsourced.clone()),
            Ok(entry) if entry.source.is_none()
        ),
    );
    check(
        "a stored entry always has a source",
        serde_json::from_value::<DigestEntry>(unsourced).is_err(),
    );
    check(
        "a slot needs no fold",
        matches!(
            serde_json::from_value::<DigestSlot>(
                json!({ "timezone": "Asia/Kolkata", "local_time": "09:00" })
            ),
            Ok(slot) if slot.fold.is_none()
        ),
    );
}
