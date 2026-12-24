use std::path::Path;

use rightkit_creator_acquisition::{analysis_root, hash16, ACQ_STAGES, METHODS, WRITE_METHODS};
use rightkit_social_publish::protocol::Scope;
use serde_json::json;

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let scope = |account: &str| Scope {
        venture: "v".into(),
        channel: "c".into(),
        account: account.into(),
    };
    check(
        "reference media is kept under the channel's own folder",
        matches!(
            analysis_root(Path::new("store"), &scope("a")),
            Ok(path) if path.ends_with("v/c/a")
        ),
    );
    check(
        "a scope that would leave its folder is refused",
        matches!(
            analysis_root(Path::new("store"), &scope("..")),
            Err(("bad_input", _))
        ),
    );
    let first = hash16(&json!({ "a": 1, "b": 2 }));
    check(
        "an input hash is 16 digits and ignores key order",
        first.len() == 16 && first == hash16(&json!({ "b": 2, "a": 1 })),
    );
    check(
        "the chain runs from catalogue to playbook",
        ACQ_STAGES.first() == Some(&"catalogue") && ACQ_STAGES.last() == Some(&"playbook"),
    );
    check(
        "every writing method is routed",
        WRITE_METHODS.iter().all(|method| METHODS.contains(method)),
    );
}
