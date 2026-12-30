//! The rules at their lowest layer. The TypeScript behaviour tests run the same rules through the WebAssembly build.

use serde_json::{json, Value};

use super::forms::Field;
use super::frames::{propose_origin, FillTarget};
use super::lockdown::{self, Event, LockState};
use super::routing::{self, Action, Mode, Relay, Sender};
use super::{login, page, popup, sites, wire};

fn target() -> FillTarget {
    FillTarget {
        tab_id: 1,
        frame_id: 0,
        document_id: "doc1".into(),
        origin: "https://site.example".into(),
        top_origin: "https://site.example".into(),
        top_document_id: "doc1".into(),
    }
}

fn facts(kind: &str) -> Value {
    json!({ "type": kind, "disabled": false, "readOnly": false, "ariaHidden": false, "display": "block",
        "visibility": "visible", "opacity": "1", "hit": "self" })
}

fn raw_field(key: &str, kind: &str, autocomplete: &str) -> Value {
    json!({ "key": key, "formId": "form0", "autocomplete": autocomplete, "name": key, "id": key,
        "box": { "x": 1, "y": 1, "width": 100, "height": 20 }, "facts": facts(kind) })
}

fn raw_page(fields: Vec<Value>, snapshot: Value) -> Value {
    json!({ "viewport": { "width": 800, "height": 600 }, "forms": { "form0": snapshot.to_string() }, "fields": fields })
}

#[test]
fn origins_are_https_names_only() {
    assert_eq!(
        propose_origin("https://Site.Example:443/a?b#c"),
        Ok("https://site.example".into())
    );
    assert_eq!(propose_origin("http://site.example/"), Err("insecure_page"));
    assert_eq!(propose_origin("https://u@site.example/"), Err("userinfo"));
    assert_eq!(propose_origin("https://0x7f.1/"), Err("ip_literal"));
    assert_eq!(propose_origin("https://[::1]/"), Err("ip_literal"));
    assert_eq!(propose_origin("nope"), Err("bad_url"));
}

#[test]
fn lockdown_never_starts_open_and_old_replies_do_not_win() {
    let start = lockdown::initial();
    assert_eq!(lockdown::guard(&start, 0.0), Err("unconfirmed"));
    let locked = lockdown::next(
        &start,
        Event::Reply {
            raw: &json!({ "locked": true, "agent_sessions": 1, "epoch": 2 }),
            at: 20.0,
        },
    );
    let old = lockdown::next(
        &locked,
        Event::Reply {
            raw: &json!({ "locked": false, "agent_sessions": 0, "epoch": 2 }),
            at: 10.0,
        },
    );
    assert!(matches!(old, LockState::Locked { .. }));
}

#[test]
fn a_foreign_submit_button_makes_the_login_refused() {
    let snapshot = json!(["https://site.example/in", ["submit", "https://evil.test/x"]]);
    let fields = vec![
        raw_field("u", "text", "username"),
        raw_field("p", "password", "current-password"),
    ];
    let report =
        page::judge_report(&raw_page(fields, snapshot)).and_then(|r| login::parse_page_report(&r));
    let Some(report) = report else {
        return assert!(report.is_some());
    };
    assert_eq!(
        login::choose_login(&report, &target()).map(|_| ()),
        Err("submit_cross_origin")
    );
}

#[test]
fn a_covered_or_read_only_field_is_not_filled() {
    let mut covered = raw_field("p", "password", "current-password");
    covered["facts"]["hit"] = "other".into();
    let mut readonly = raw_field("q", "password", "current-password");
    readonly["facts"]["readOnly"] = true.into();
    let raw = raw_page(vec![covered, readonly], json!(["https://site.example/in"]));
    let report = page::judge_report(&raw).and_then(|r| login::parse_page_report(&r));
    let Some(report) = report else {
        return assert!(report.is_some());
    };
    assert_eq!(
        login::choose_login(&report, &target()).map(|_| ()),
        Err("no_login_form")
    );
}

#[test]
fn expectations_name_only_the_fields_written() {
    let raw = raw_page(
        vec![raw_field("u", "text", ""), raw_field("p", "password", "")],
        json!(["a"]),
    );
    let expect = page::expectations(&raw, "form0", &["p"]);
    assert!(expect["fields"]["p"].is_object() && expect["fields"]["u"].is_null());
    assert_eq!(expect["form"], Value::from(json!(["a"]).to_string()));
}

#[test]
fn a_submitted_form_is_judged_to_one_password_and_its_name() {
    let message = json!({ "viewport": { "width": 800, "height": 600 },
        "fields": [raw_field("u", "text", "username"), raw_field("p", "password", ""), raw_field("c", "password", "")],
        "values": { "u": "sam", "p": "x1", "c": "x1" } });
    let capture = page::judge_capture(&message).ok().flatten();
    assert_eq!(
        capture.map(|c| (c.username, c.password)),
        Some(("sam".into(), "x1".into()))
    );
    let mut differ = message.clone();
    differ["values"]["c"] = "x2".into();
    assert!(matches!(page::judge_capture(&differ), Ok(None)));
}

#[test]
fn a_page_click_is_bound_to_one_page_load() {
    assert_eq!(
        wire::gesture_params(&target(), "i1"),
        json!({ "origin": "https://site.example", "item_id": "i1", "document_id": "doc1", "frame_id": 0 })
    );
    let filled = wire::fill_params(&target(), "i1", Some(&"t".into()));
    assert_eq!(
        (&filled["document_id"], &filled["token"]),
        (&Value::from("doc1"), &Value::from("t"))
    );
    assert!(wire::fill_params(&target(), "i1", None)
        .get("document_id")
        .is_none());
}

#[test]
fn a_one_time_code_field_is_taken_only_when_there_is_one() {
    let fields: Vec<Field> = vec![];
    assert!(fields.is_empty());
    let one = raw_page(
        vec![raw_field("o", "text", "one-time-code")],
        json!(["https://site.example/in"]),
    );
    let two = raw_page(
        vec![
            raw_field("o", "text", "one-time-code"),
            raw_field("n", "text", "one-time-code"),
        ],
        json!(["https://site.example/in"]),
    );
    for (raw, found) in [(one, true), (two, false)] {
        let report = page::judge_report(&raw).and_then(|r| login::parse_page_report(&r));
        let Some(report) = report else {
            return assert!(report.is_some());
        };
        assert_eq!(wire::code_field(&report, &target()).is_ok(), found);
    }
}

#[test]
fn each_message_has_one_allowed_sender() {
    let popup_sender = Sender {
        own_extension: true,
        has_tab: false,
        tab_id: None,
        frame_id: None,
        url: Some("p"),
    };
    let content = Sender {
        own_extension: true,
        has_tab: true,
        tab_id: Some(1),
        frame_id: Some(0),
        url: Some("https://s.example/"),
    };
    let gesture = Mode {
        gesture: true,
        offers: false,
    };
    let polling = Mode {
        gesture: false,
        offers: false,
    };
    let route = |kind, sender, mode| routing::route(kind, sender, "p", mode);
    assert_eq!(route("popup:fill", popup_sender, gesture), Ok(Action::Fill));
    assert_eq!(route("popup:fill", content, gesture), Err("bad_sender"));
    assert_eq!(
        route("vault:captured", popup_sender, polling),
        Err("bad_sender")
    );
    assert_eq!(
        route("vault:captured", content, gesture),
        Err("bad_message")
    );
    assert_eq!(
        route("popup:save", popup_sender, gesture),
        Err("nothing_to_save")
    );
    assert_eq!(
        route("popup:never", popup_sender, polling),
        Err("bad_message")
    );
    assert_eq!(
        route("vault.list", popup_sender, polling),
        Err("bad_message")
    );
}

#[test]
fn only_listed_vault_requests_are_relayed_and_secret_ones_take_a_click() {
    let clicked = |id: &str| {
        Ok(Relay::Clicked {
            item_id: Some(id.into()),
        })
    };
    assert_eq!(routing::relay("popup.search", &json!({})), Ok(Relay::Plain));
    assert_eq!(routing::relay("popup.recent", &json!({})), Ok(Relay::Plain));
    assert_eq!(
        routing::relay("popup.create", &json!({ "title": "t" })),
        clicked("new")
    );
    assert_eq!(
        routing::relay("popup.copy", &json!({ "id": "i1" })),
        clicked("i1")
    );
    assert_eq!(
        routing::relay("popup.reveal", &json!({ "id": "i1" })),
        clicked("i1")
    );
    assert_eq!(routing::relay("vault.list", &json!({})), Err("bad_message"));
}

#[test]
fn a_refused_state_offers_nothing() {
    for (lock, kind) in [("locked", "locked"), ("none", "unconfirmed")] {
        assert_eq!(
            popup::view(&json!({ "lock": lock }), &1.into()),
            json!({ "kind": kind })
        );
    }
}

#[test]
fn a_private_host_needs_an_opt_in() {
    let rules = sites::SiteRules::default();
    assert_eq!(
        sites::site_verdict(&rules, "https://nas.local/"),
        Err("private_not_opted_in")
    );
    assert_eq!(sites::site_verdict(&rules, "https://site.example/"), Ok(()));
}

#[test]
fn hit_facts_place_refusal_same_facts_and_form_unchanged_are_judged_in_rust() {
    use super::page::{
        classify_hit, expectations_for_origin, form_unchanged, judge_write_refusal, place_refusal,
        same_facts, HitFacts, PlaceSnapshot,
    };

    assert_eq!(
        classify_hit(&HitFacts {
            present: false,
            same: false,
            inside: false,
            label: false,
        }),
        "none"
    );
    assert_eq!(
        classify_hit(&HitFacts {
            present: true,
            same: true,
            inside: true,
            label: false,
        }),
        "self"
    );
    assert_eq!(
        classify_hit(&HitFacts {
            present: true,
            same: false,
            inside: true,
            label: false,
        }),
        "inside"
    );
    assert_eq!(
        classify_hit(&HitFacts {
            present: true,
            same: false,
            inside: false,
            label: true,
        }),
        "label"
    );
    assert_eq!(
        classify_hit(&HitFacts {
            present: true,
            same: false,
            inside: false,
            label: false,
        }),
        "other"
    );

    let ok_place = PlaceSnapshot {
        locked: false,
        top_frame: true,
        origin: "https://site.example".into(),
        visibility: "visible".into(),
    };
    assert_eq!(place_refusal(&ok_place, "https://site.example"), None);
    assert_eq!(
        place_refusal(
            &PlaceSnapshot {
                locked: true,
                ..ok_place.clone()
            },
            "https://site.example"
        ),
        Some("locked")
    );
    assert_eq!(
        place_refusal(
            &PlaceSnapshot {
                top_frame: false,
                ..ok_place.clone()
            },
            "https://site.example"
        ),
        Some("not_top_frame")
    );
    assert_eq!(
        place_refusal(&ok_place, "https://other.example"),
        Some("navigated")
    );
    assert_eq!(
        place_refusal(
            &PlaceSnapshot {
                visibility: "hidden".into(),
                ..ok_place.clone()
            },
            "https://site.example"
        ),
        Some("not_visible")
    );

    assert!(form_unchanged(None, None, None, None));
    assert!(form_unchanged(Some(true), Some("a"), Some("a"), Some("a")));
    assert!(!form_unchanged(
        Some(false),
        Some("a"),
        Some("a"),
        Some("a")
    ));
    assert!(!form_unchanged(Some(true), Some("b"), Some("a"), Some("a")));

    let mut raw_hit_field = raw_field("p", "password", "current-password");
    raw_hit_field["facts"]["hit"] =
        json!({ "present": true, "same": true, "inside": false, "label": false });
    let raw = raw_page(
        vec![raw_hit_field.clone()],
        json!(["https://site.example/in"]),
    );
    let expect = expectations_for_origin(&raw, "form0", &["p"], "https://site.example");
    assert!(expect["place"].is_string());
    assert!(expect["stamps"]["p"].is_string());
    assert!(expect["formStamp"].is_string());
    assert!(same_facts(&raw_hit_field["facts"], &expect["fields"]["p"]));
    let mut ro = raw_hit_field["facts"].clone();
    ro["readOnly"] = true.into();
    assert!(!same_facts(&ro, &expect["fields"]["p"]));

    let msg = json!({
        "type": "vault:fill",
        "origin": "https://site.example",
        "formId": "form0",
        "passwordKey": "p",
        "usernameKey": null,
        "expect": expect,
    });
    let base_snap = json!({
        "place": { "locked": false, "topFrame": true, "origin": "https://site.example", "visibility": "visible" },
        "formKnown": true,
        "formConnected": true,
        "formSnapshot": json!(["https://site.example/in"]).to_string(),
        "describedForm": json!(["https://site.example/in"]).to_string(),
        "fields": { "p": { "formId": "form0", "facts": ro } },
    });
    assert_eq!(
        judge_write_refusal(&json!({ "ok": false, "snapshot": base_snap }), &msg),
        Some("field_not_usable")
    );
}

#[test]
fn submit_capture_filters_non_capturable_input_types_in_rust() {
    let hidden = raw_field("csrf", "hidden", "");
    let message = json!({
        "viewport": { "width": 800, "height": 600 },
        "fields": [hidden, raw_field("u", "text", "username"), raw_field("p", "password", "")],
        "values": { "csrf": "secret-token", "u": "sam", "p": "x1" }
    });
    let capture = page::judge_capture(&message).ok().flatten();
    assert_eq!(
        capture.map(|c| (c.username, c.password)),
        Some(("sam".into(), "x1".into()))
    );
}

/// A made-up page of one form: where it sends, whether it has a submit button, and its fields.
fn step_page(action: &str, button: bool, fields: Vec<Value>) -> Value {
    let snapshot = if button {
        json!([action, ["submit", null]])
    } else {
        json!([action])
    };
    raw_page(fields, snapshot)
}

fn chosen(raw: &Value) -> Result<login::Chosen, &'static str> {
    let report = page::judge_report(raw)
        .and_then(|r| login::parse_page_report(&r))
        .ok_or("unreadable")?;
    login::choose_fill(&report, &target(), |form| {
        page::has_submit_control(raw, form)
    })
}

/// `value` with the text at `pointer` replaced.
fn with(mut value: Value, pointer: &str, to: &str) -> Value {
    if let Some(slot) = value.pointer_mut(pointer) {
        *slot = to.into();
    }
    value
}

fn named(key: &str, kind: &str, autocomplete: &str, name: &str) -> Value {
    let field = with(raw_field(key, kind, autocomplete), "/name", name);
    with(field, "/id", name)
}

const SITE: &str = "https://site.example";

#[test]
fn a_clear_user_name_step_is_filled_with_the_name_alone() {
    let hidden_password = with(
        raw_field("p", "password", "current-password"),
        "/facts/display",
        "none",
    );
    let pages = [
        (
            "declared",
            step_page(
                &format!("{SITE}/in"),
                false,
                vec![named("u", "text", "username webauthn", "a")],
            ),
        ),
        (
            "email where it signs in",
            step_page(
                &format!("{SITE}/users/sign_in"),
                false,
                vec![named("u", "email", "email", "e")],
            ),
        ),
        (
            "email beside a hidden password",
            step_page(
                &format!("{SITE}/next"),
                false,
                vec![named("u", "email", "email", "e"), hidden_password],
            ),
        ),
        (
            "name and button",
            step_page(
                &format!("{SITE}/next"),
                true,
                vec![named("u", "text", "", "user_name")],
            ),
        ),
    ];
    for (what, raw) in pages {
        let Ok(login::Chosen::UserName(step)) = chosen(&raw) else {
            unreachable!("{what}: {:?}", chosen(&raw))
        };
        let write = page::user_name_write(&step, &raw, SITE, "sam");
        assert_eq!(write.get("type"), Some(&json!("vault:write")), "{what}");
        assert_eq!(
            write.get("steps"),
            Some(&json!([{ "fieldKey": "u", "value": "sam" }])),
            "{what}"
        );
        assert!(write.get("password").is_none(), "{what}");
        assert!(write.get("passwordKey").is_none(), "{what}");
    }
}

#[test]
fn a_search_newsletter_sign_up_or_unclear_field_is_not_a_user_name_step() {
    let page = |action: &str, button: bool, fields: Vec<Value>| {
        step_page(&format!("{SITE}{action}"), button, fields)
    };
    let user = || named("u", "text", "username", "username");
    let pages = [
        (
            "search box",
            page("/search", true, vec![named("u", "search", "", "q")]),
        ),
        (
            "text search box",
            page("/find", true, vec![named("u", "text", "", "search")]),
        ),
        (
            "newsletter",
            page(
                "/newsletter",
                true,
                vec![named("u", "email", "email", "email")],
            ),
        ),
        (
            "footer email",
            page("/", true, vec![named("u", "email", "email", "email")]),
        ),
        (
            "bare email name",
            page("/login", true, vec![named("u", "email", "", "email")]),
        ),
        ("sign-up address", page("/signup", true, vec![user()])),
        ("reset", page("/password/reset", true, vec![user()])),
        (
            "two fields",
            page(
                "/next",
                true,
                vec![user(), named("n", "text", "name", "name")],
            ),
        ),
        (
            "new password beside it",
            page(
                "/next",
                true,
                vec![
                    user(),
                    with(
                        raw_field("p", "password", "new-password"),
                        "/facts/display",
                        "none",
                    ),
                ],
            ),
        ),
        (
            "name without a button",
            page("/next", false, vec![named("u", "text", "", "username")]),
        ),
        (
            "declared as something else",
            page(
                "/next",
                true,
                vec![named("u", "text", "nickname", "username")],
            ),
        ),
        (
            "one-time code",
            page(
                "/login",
                true,
                vec![named("u", "text", "one-time-code", "username")],
            ),
        ),
        (
            "shown password elsewhere",
            page(
                "/next",
                true,
                vec![
                    user(),
                    with(
                        raw_field("p", "password", "new-password"),
                        "/formId",
                        "document",
                    ),
                ],
            ),
        ),
    ];
    for (what, raw) in pages {
        assert_eq!(chosen(&raw).map(|_| ()), Err("no_login_form"), "{what}");
    }
}

#[test]
fn a_user_name_step_passes_the_same_target_checks_and_must_not_change_under_the_fill() {
    let user = || vec![named("u", "text", "username", "username")];
    for (action, refusal) in [
        ("https://evil.test/in", "submit_cross_origin"),
        ("http://site.example/in", "submit_not_https"),
    ] {
        let raw = step_page(action, true, user());
        assert_eq!(chosen(&raw).map(|_| ()), Err(refusal), "{action}");
    }
    let step = chosen(&step_page(&format!("{SITE}/in"), true, user()));
    let elsewhere = chosen(&step_page(&format!("{SITE}/other"), true, user()));
    let password = chosen(&step_page(
        &format!("{SITE}/in"),
        true,
        vec![raw_field("p", "password", "current-password")],
    ));
    let (Ok(step), Ok(elsewhere), Ok(password)) = (step, elsewhere, password) else {
        unreachable!("all three pages are filled")
    };
    assert_eq!(login::same_step(&step, &step), Ok(()));
    for after in [&elsewhere, &password] {
        assert_eq!(login::same_step(&step, after), Err("binding_changed"));
    }
    assert_eq!(login::same_step(&password, &step), Err("binding_changed"));
}

#[test]
fn login_fallback_to_password_only_is_decided_in_rust() {
    let u = raw_field("u", "text", "username");
    let p = raw_field("p", "password", "current-password");
    let raw = raw_page(
        vec![u.clone(), p.clone()],
        json!(["https://site.example/in"]),
    );
    let expect = page::expectations_for_origin(&raw, "form0", &["u", "p"], "https://site.example");
    let msg = json!({
        "type": "vault:fill",
        "origin": "https://site.example",
        "formId": "form0",
        "usernameKey": "u",
        "passwordKey": "p",
        "expect": expect,
    });
    let mut ro_u = u["facts"].clone();
    ro_u["readOnly"] = true.into();
    let only_user_changed = json!({
        "ok": false,
        "snapshot": {
            "place": { "locked": false, "topFrame": true, "origin": "https://site.example", "visibility": "visible" },
            "formKnown": true,
            "formConnected": true,
            "formSnapshot": json!(["https://site.example/in"]).to_string(),
            "describedForm": json!(["https://site.example/in"]).to_string(),
            "fields": {
                "u": { "formId": "form0", "facts": ro_u },
                "p": { "formId": "form0", "facts": p["facts"] },
            },
        }
    });
    assert!(page::login_password_only_fallback(&only_user_changed, &msg));

    let mut ro_p = p["facts"].clone();
    ro_p["readOnly"] = true.into();
    let password_changed = json!({
        "ok": false,
        "snapshot": {
            "place": { "locked": false, "topFrame": true, "origin": "https://site.example", "visibility": "visible" },
            "formKnown": true,
            "formConnected": true,
            "formSnapshot": json!(["https://site.example/in"]).to_string(),
            "describedForm": json!(["https://site.example/in"]).to_string(),
            "fields": {
                "u": { "formId": "form0", "facts": u["facts"] },
                "p": { "formId": "form0", "facts": ro_p },
            },
        }
    });
    assert!(!page::login_password_only_fallback(&password_changed, &msg));
}
