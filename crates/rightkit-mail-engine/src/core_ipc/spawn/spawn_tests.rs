use serde_json::Value;

use super::Handshake;

fn handshake(agent: bool) -> Handshake {
    Handshake {
        suite_root: "/private/suite".into(),
        data_dir: "/data/ExampleMail".into(),
        agent,
        prepare: !agent,
        hold_outside: true,
    }
}

#[test]
fn the_handshake_line_never_carries_the_secret_and_has_no_defaults() {
    for agent in [true, false] {
        let line = handshake(agent).to_line();
        assert!(
            !line.contains("secret"),
            "the secret is the first stdin line, not a field"
        );
        assert_eq!(
            Handshake::read(&mut line.as_bytes()).unwrap(),
            handshake(agent)
        );
    }
    // Every field is required, so the core never starts on a guessed setting.
    let full: Value = serde_json::from_str(&handshake(true).to_line()).unwrap();
    for key in [
        "v",
        "suite_root",
        "data_dir",
        "agent",
        "prepare",
        "hold_outside",
    ] {
        let mut partial = full.clone();
        partial.as_object_mut().unwrap().remove(key);
        let text = format!("{partial}\n");
        assert!(Handshake::read(&mut text.as_bytes()).is_err(), "{key}");
    }
    // Empty input and an oversized line are refused, not read without bound.
    assert!(Handshake::read(&mut "".as_bytes()).is_err());
    let huge = format!("{{\"v\":2,\"pad\":\"{}\"}}\n", "x".repeat(70_000));
    assert!(Handshake::read(&mut huge.as_bytes()).is_err());
}
