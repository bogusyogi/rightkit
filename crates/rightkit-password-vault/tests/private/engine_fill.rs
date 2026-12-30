use super::super::adversarial_tests::{remove_temp_vault, setup_commands};
use super::*;

const PAGE: &str = "https://shop.example";

#[test]
fn a_picked_card_or_identity_gives_only_what_a_form_needs() -> Result<(), JobError> {
    let (path, cmds, col) = setup_commands("fill");
    let save = |kind: &str, fields: Value, secrets: Value| -> JobResult<String> {
        let saved = cmds.dispatch(
            "vault.save",
            &json!({ "collection": col, "kind": kind, "title": "Synthetic", "origins": [],
                "fields": fields, "secrets": secrets }),
        )?;
        Ok(text(&saved, "id")?.to_string())
    };
    let card = save(
        "card",
        json!({ "cardholder": "A Person", "expiry": "04/2031" }),
        json!({ "number": "4242424242424242", "cvc": "123", "pin": "9876" }),
    )?;
    let person = save(
        "identity",
        json!({ "full_name": "A Person", "date_of_birth": "1990-01-02", "email": "a@example.com",
            "address.home.line1": "1 High Street", "address.home.city": "Leeds",
            "address.home.country": "GB" }),
        json!({}),
    )?;
    let ext = Caller {
        channel: Channel::Extension,
        conn: 1,
        peer: &NoPeer,
    };
    let session = super::super::surfaces::open_extension_for_test(&cmds, "one")?;
    let with_session = |params: &Value| {
        let mut params = params.clone();
        if let Some(map) = params.as_object_mut() {
            map.insert("session".into(), json!(session));
        }
        params
    };
    let ask = |method: &str, params: Value| cmds.dispatch_as(&ext, method, &with_session(&params));
    let code = |r: JobResult<Value>| r.err().map(|e| e.code);

    let list = ask("vault.fill.list", json!({ "url": PAGE, "kind": "card" }))?.to_string();
    assert!(list.contains("4242") && !list.contains("42424"), "{list}");
    let answer = |approve: bool| -> JobResult<Value> {
        let waiting = cmds.dispatch("vault.owner.pending", &json!({}))?;
        let one = waiting.pointer("/requests/0").cloned().unwrap_or_default();
        cmds.dispatch(
            "vault.owner.decide",
            &json!({ "request": text(&one, "request")?, "approve": approve }),
        )?;
        Ok(one)
    };
    let reveal = |params: Value| ask("vault.fill.reveal", params);
    // Nothing leaves before the window approves; asking again neither adds a request nor gets past it.
    let number = json!({ "url": PAGE, "kind": "card", "id": card });
    for _ in 0..3 {
        assert_eq!(
            code(reveal(number.clone())).as_deref(),
            Some("approval_pending")
        );
    }
    let shown = answer(true)?;
    assert_eq!(shown.get("origin"), Some(&json!(PAGE)));
    assert_eq!(shown.get("action"), Some(&json!("fill")));
    let named: Vec<&str> = shown
        .get("wanted")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|w| w.get("field").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(named, ["number", "cardholder", "expiry"]);
    // The approval is for the number on that page: not for the code, not for another page or connection.
    let coded = json!({ "url": PAGE, "kind": "card", "id": card, "cvc": true });
    let elsewhere = json!({ "url": "https://other.example", "kind": "card", "id": card });
    assert_eq!(
        code(reveal(coded.clone())).as_deref(),
        Some("approval_pending")
    );
    assert_eq!(code(reveal(elsewhere)).as_deref(), Some("busy"));
    let stranger = Caller {
        channel: Channel::Extension,
        conn: 2,
        peer: &NoPeer,
    };
    assert_eq!(
        code(cmds.dispatch_as(&stranger, "vault.fill.reveal", &with_session(&number))).as_deref(),
        Some("approval_pending")
    );
    let plain = reveal(number.clone())?;
    assert_eq!(
        plain,
        json!({ "holder": "A Person", "number": "4242424242424242", "expiry_month": "04",
            "expiry_year": "2031", "cvc": "" })
    );
    // Used once, and a refusal is an answer.
    answer(true)?;
    let with = reveal(coded)?;
    answer(false)?;
    assert_eq!(
        code(cmds.dispatch_as(&stranger, "vault.fill.reveal", &with_session(&number))).as_deref(),
        Some("denied")
    );
    assert_eq!(code(reveal(number)).as_deref(), Some("approval_pending"));
    answer(false)?;
    assert_eq!(text(&with, "cvc")?, "123");
    assert!(!with.to_string().contains("9876"));

    let list = ask(
        "vault.fill.list",
        json!({ "url": PAGE, "kind": "identity" }),
    )?;
    assert_eq!(list.pointer("/items/0/address"), Some(&json!("home")));
    assert!(!list.to_string().contains("High Street"));
    let home = json!({ "url": PAGE, "kind": "identity", "id": person, "address": "home" });
    assert_eq!(
        code(reveal(home.clone())).as_deref(),
        Some("approval_pending")
    );
    assert_eq!(
        answer(true)?.pointer("/wanted/0/field"),
        Some(&json!("address.home"))
    );
    let who = reveal(home)?;
    assert_eq!(text(&who, "city")?, "Leeds");
    assert!(!who.to_string().contains("1990"));

    // The wrong kind, a page that is not https, another channel.
    let crossed = json!({ "url": PAGE, "kind": "identity", "id": card });
    assert_eq!(
        code(ask("vault.fill.reveal", crossed)).as_deref(),
        Some("no_match")
    );
    let insecure = json!({ "url": "http://shop.example", "kind": "card", "id": card });
    assert_eq!(
        code(ask("vault.fill.reveal", insecure.clone())).as_deref(),
        Some("origin_refused")
    );
    assert_eq!(
        code(cmds.dispatch("vault.fill.reveal", &insecure)).as_deref(),
        Some("forbidden")
    );

    // A password made in the browser is kept with the generated ones; while locked none is made.
    let made = ask("vault.generate", json!({ "length": 24 }))?;
    assert_eq!(text(&made, "value")?.len(), 24);
    let kept = cmds.dispatch("vault.generated.list", &json!({}))?;
    assert_eq!(kept.pointer("/values/0/length"), Some(&json!(24)));
    // The command line locks every surface; the window's Lock button would leave the extension open.
    let command_line = Caller {
        channel: Channel::Other,
        conn: 3,
        peer: &NoPeer,
    };
    cmds.dispatch_as(&command_line, "vault.lock", &json!({}))?;
    assert_eq!(
        code(ask("vault.generate", json!({}))).as_deref(),
        Some("locked")
    );
    remove_temp_vault(&path);
    Ok(())
}

#[test]
fn an_expiry_is_read_as_people_write_it_or_left_out() {
    for text in ["4/31", "04/2031", "2031-04", "0431", "042031", " 04 / 31 "] {
        assert_eq!(
            expiry(text),
            ("04".to_string(), "2031".to_string()),
            "{text}"
        );
    }
    for text in ["", "13/31", "0/31", "April", "4/3", "1/2/31"] {
        assert_eq!(expiry(text), Default::default(), "{text}");
    }
}
