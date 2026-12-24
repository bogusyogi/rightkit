use rightkit_social_triggers::protocol::{ActionSpec, TriggerSpec, ACTION_KINDS, DM_WINDOW_SECS};
use rightkit_social_triggers::{METHODS, WRITE_METHODS};
use serde_json::json;

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let trigger = serde_json::from_value::<TriggerSpec>(
        json!({ "kind": "comment_keyword", "keyword": "guide" }),
    );
    check(
        "a comment keyword trigger reads from its wire form",
        matches!(trigger, Ok(TriggerSpec::CommentKeyword { keyword }) if keyword == "guide"),
    );
    let actions = [
        ActionSpec::Reply { text: "hi".into() },
        ActionSpec::Dm { text: "hi".into() },
        ActionSpec::Repost,
    ];
    let kinds: Vec<String> = actions
        .iter()
        .filter_map(|action| serde_json::to_value(action).ok())
        .filter_map(|value| value["kind"].as_str().map(str::to_string))
        .collect();
    check("each action writes its listed kind", kinds == ACTION_KINDS);
    check(
        "a direct message window is one day",
        DM_WINDOW_SECS == 86_400,
    );
    check(
        "a proposal is decided through a writing method",
        WRITE_METHODS.contains(&"trigger.proposal_decide"),
    );
    check(
        "every writing method is routed",
        WRITE_METHODS.iter().all(|method| METHODS.contains(method)),
    );
}
