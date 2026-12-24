use rightkit_video_delivery::{
    handle_method, BatchError, DeliveryConfig, DeliveryHost, Engine, QaTools, METHODS,
    PLATFORM_PRESETS,
};
use serde_json::{json, Value};

const CONFIG: DeliveryConfig = DeliveryConfig {
    platforms: PLATFORM_PRESETS,
    engine: Engine::Cutright,
    engine_version: "0.0.0",
    manifest_schema: "consumer.export-manifest.v1",
    thumbnail_width: 1280,
    not_produced: "not produced here",
    unknown_platform: "no preset",
    no_platform: "no platform has a preset",
    thumbnail_alt: |name| format!("Frame from {name}"),
};

const BRIEF: &str = r#"{
  "contract": "content-brief", "contractVersion": "1.1.0", "briefId": "brief.consumer", "revision": 1,
  "briefType": "talking_head", "channel": {"venture": "v", "channel": "c", "account": "a"},
  "platforms": ["youtube", "nowhere"], "deliverables": ["video"],
  "review": {"mode": "manual", "policyRevision": 1},
  "stages": [{"id": "script", "requestId": "req.script.1",
    "inputHash": "blake3:2222222222222222222222222222222222222222222222222222222222222222",
    "dependsOn": []}]
}"#;

struct NoEngine;

impl DeliveryHost for NoEngine {
    fn call(
        &self,
        method: &str,
        _: &Value,
        _: &mut dyn FnMut(&Value),
    ) -> Result<Value, BatchError> {
        Err(BatchError::bad(format!("no engine for {method}")))
    }

    fn qa_tools(&self) -> Result<QaTools, BatchError> {
        Err(BatchError::bad("no media tools"))
    }
}

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    check("two methods", METHODS.len() == 2);
    let input = std::env::temp_dir().join(format!("rk-delivery-{}.json", std::process::id()));
    check(
        "the brief is written",
        std::fs::write(&input, BRIEF).is_ok(),
    );
    let reply = handle_method(
        &CONFIG,
        "brief.check",
        &json!({"input": input}),
        &NoEngine,
        false,
        &mut |_| {},
    );
    let Some(Ok(reply)) = reply else {
        eprintln!("FAIL: brief.check");
        std::process::exit(1);
    };
    check(
        "one render is planned",
        reply["plan"]["renders"][0]["preset"] == "youtube",
    );
    check(
        "the unknown platform is skipped",
        reply["plan"]["skipped"][0]["item"] == "platform:nowhere",
    );
    check(
        "another method is not ours",
        handle_method(&CONFIG, "render", &json!({}), &NoEngine, false, &mut |_| {}).is_none(),
    );
    println!("OK rightkit-video-delivery 0.1.0 (registry consumer, public API)");
}
