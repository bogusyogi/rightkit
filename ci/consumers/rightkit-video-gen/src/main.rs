use rightkit_video_gen::{locate_engine, AssembleReq, GenerateReq, RequestedKind};
use serde_json::json;

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let request = GenerateReq::from_params(&json!({
        "dir": "project", "kind": "b-roll",
        "input": {"provider": "p", "model": "m", "prompt": "a harbour"},
    }));
    check(
        "a request is read",
        matches!(&request, Ok(r) if r.kind == RequestedKind::Broll && !r.place),
    );
    check(
        "an unknown kind is refused",
        matches!(RequestedKind::parse("poster"), Err(e) if e.code("engine") == "bad_input"),
    );
    check(
        "an assemble without input is refused",
        AssembleReq::from_params(&json!({"dir": "project"})).is_err(),
    );
    let missing = locate_engine(None, &[], "engine", "not installed", "no engine");
    check(
        "a missing engine is named",
        matches!(missing, Err(e) if e.code("engine") == "engine_not_installed"),
    );
    println!("OK rightkit-video-gen 0.1.0 (registry consumer, public API)");
}
