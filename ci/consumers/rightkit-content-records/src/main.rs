use rightkit_content_records::rules::{
    content_id_of, earliest_free, effective_state, metric_name_ok,
};
use rightkit_content_records::{METHODS, WRITE_METHODS};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let after_expiry = 4_000_000_000;
    check(
        "a record past its expiry reads expired",
        matches!(
            effective_state("active", Some("2026-01-01T00:00:00Z"), after_expiry),
            Ok(state) if state == "expired"
        ),
    );
    check(
        "a withdrawn record stays withdrawn",
        matches!(
            effective_state("withdrawn", None, after_expiry),
            Ok(state) if state == "withdrawn"
        ),
    );
    check(
        "a cooldown moves the next use past the last one",
        earliest_free(100, &[100], 50) == 150,
    );
    check(
        "a record id may not hold the occurrence separator",
        matches!(content_id_of("clip@1"), Err(("bad_input", _))),
    );
    check(
        "a metric name is lower case",
        metric_name_ok("saves") && !metric_name_ok("Saves"),
    );
    check(
        "every writing method is routed",
        WRITE_METHODS.iter().all(|method| METHODS.contains(method)),
    );
}
