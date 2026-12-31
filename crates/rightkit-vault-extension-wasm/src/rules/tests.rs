//! The rules at their lowest layer. The TypeScript behaviour tests run the same rules through the WebAssembly build.

use serde_json::{json, Value};

use super::forms::Field;
use super::frames::{propose_origin, FillTarget};
use super::lockdown::{self, Event, LockState};
use super::routing::{self, Action, Mode, Relay, Sender};
use super::{holds, login, page, popup, sites, wire};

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
    json!({ "viewport": { "width": 800, "height": 600 }, "forms": { "form0": snapshot.to_string() }, "fields": fields,
        "otherControls": [], "address": "https://site.example/start" })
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
fn an_offer_with_candidates_holds_no_secret_and_each_choice_names_its_login() {
    let verdict = json!({ "kind": "new", "title": "", "offer": 7,
        "candidates": [{ "id": "a", "title": "Shop", "username": "sam", "password": "made-up" }] });
    let offer = holds::Offer::read(&verdict).unwrap_or_else(|| holds::Offer {
        kind: String::new(),
        title: String::new(),
        offer: None,
        candidates: Vec::new(),
        id: None,
    });
    assert_eq!(offer.offer, Some(7));
    assert!(offer.names("a") && !offer.names("b"));
    let held = json!(offer);
    assert!(!held.to_string().contains("made-up"), "{held}");
    // An older app's answer has neither.
    let plain = holds::Offer::read(&json!({ "kind": "update", "title": "Shop" }));
    assert_eq!(
        plain.map(|o| (o.offer, o.candidates.len())),
        Some((None, 0))
    );
    assert_eq!(holds::Offer::read(&json!({ "kind": "none" })), None);

    let state = json!({ "lock": "open", "exists": true, "unlocked": true,
        "pending": { "username": "", "updateId": null, "choices": held.get("candidates") } });
    let view = popup::view(&state, &1.into());
    assert_eq!(view.pointer("/pending/update"), Some(&json!(false)));
    assert_eq!(
        view.pointer("/pending/choices/0/send/choiceId"),
        Some(&json!("a"))
    );
}

#[test]
fn an_answer_names_the_capture_held_and_some_refusals_keep_it() {
    let capture = |id: u64| holds::Captured {
        origin: "https://shop.example".to_string(),
        username: "sam".to_string(),
        password: "made-up".to_string(),
        at: 10.0,
        offer: None,
        id: Some(id),
    };
    let mut pending = holds::PendingStore::default();
    assert_eq!(pending.answers(1, Some(4)), Ok(()));
    pending.set(1, capture(4));
    assert_eq!(pending.answers(1, Some(4)), Ok(()));
    pending.set(1, capture(5));
    assert_eq!(pending.answers(1, Some(4)), Err("offer_replaced"));
    assert_eq!(pending.answers(1, None), Err("offer_replaced"));
    assert!(pending.waiting(1, 11.0) && !pending.waiting(2, 11.0));
    assert!(!pending.waiting(1, 10.0 + holds::PENDING_TTL_MS));

    // A restarted worker starts from the clock, past anything the last one gave out.
    assert_eq!(holds::next_capture(0, 5000.5), 5000);
    assert_eq!(holds::next_capture(5000, 5000.5), 5001);

    for code in [
        "not_offered",
        "conflict",
        "offer_replaced",
        "timeout",
        "host_unavailable",
        "engine_unavailable",
    ] {
        assert!(holds::keeps_after(code), "{code}");
    }
    assert!(!holds::keeps_after("nothing_to_save") && !holds::keeps_after("locked"));
}

#[test]
fn a_timer_ends_only_its_own_capture_and_a_queued_one_is_not_sent_twice() {
    let capture = |id: u64, origin: &str, at: f64| holds::Captured {
        origin: origin.to_string(),
        username: "sam".to_string(),
        password: "made-up".to_string(),
        at,
        offer: None,
        id: Some(id),
    };
    let mut pending = holds::PendingStore::default();
    pending.set(1, capture(1, "https://one.example", 0.0));
    pending.set(1, capture(2, "https://two.example", 100.0));
    let ttl = holds::PENDING_TTL_MS;
    assert!(!pending.expire(1, Some(1), ttl));
    assert_eq!(pending.size(), 1);
    assert!(!pending.expire(1, Some(2), ttl));
    assert!(pending.expire(1, Some(2), ttl + 100.0));
    assert_eq!(pending.size(), 0);
    assert!(pending.expire(1, Some(1), ttl));

    for code in ["timeout", "engine_unavailable", "host_unavailable"] {
        assert!(!holds::keeps_after_queue(code), "{code}");
    }
    assert!(holds::keeps_after_queue("offer_replaced") && holds::keeps_after("internal"));

    assert!(holds::by_the_person(&json!({})));
    assert!(holds::by_the_person(&json!({ "activated": true })));
    assert!(holds::by_the_person(
        &json!({ "activated": false, "typed": true })
    ));
    assert!(!holds::by_the_person(
        &json!({ "activated": false, "typed": false })
    ));
    let update = holds::Offer::read(&json!({ "kind": "update", "offer": 3, "id": "a" }));
    assert_eq!(update.and_then(|o| o.id), Some("a".to_string()));
}

#[test]
fn a_name_step_write_names_the_password_fields_it_was_judged_with() {
    let hidden = with(
        raw_field("p", "password", "current-password"),
        "/facts/display",
        "none",
    );
    let raw = step_page(
        &format!("{SITE}/in"),
        true,
        vec![named("u", "text", "username", "username"), hidden],
    );
    let Ok(login::Chosen::UserName(step)) = chosen(&raw) else {
        unreachable!("a name step")
    };
    let write = page::user_name_write(&step, &raw, SITE, "sam");
    assert!(write.pointer("/expect/passwords/p").is_some(), "{write}");
    assert!(write.pointer("/expect/passwords/u").is_none(), "{write}");
}

#[test]
fn only_a_return_address_in_the_query_is_left_out_of_the_judgement() {
    let at = |path: &str| {
        let raw = step_page(
            &format!("{SITE}/in"),
            true,
            vec![named("u", "text", "username", "username")],
        );
        chosen(&member(
            raw,
            "address",
            Some(json!(format!("{SITE}{path}"))),
        ))
    };
    for path in [
        "/login?continue=%2Fsignup",
        "/login?ReturnUrl=%2Fforgot",
        "/login?RelayState=https%3A%2F%2Fsite.example%2Fregister",
        "/login?redirect_uri=%2Fcontact",
    ] {
        assert!(at(path).is_ok(), "{path}");
    }
    for path in [
        "/help?form=/contact",
        "/help?page=https://site.example/signup",
    ] {
        assert!(at(path).is_err(), "{path}");
    }
    let long = format!("/login?state={}", "a".repeat(9000));
    assert!(at(&long).is_err());
}

#[test]
fn a_password_step_must_still_be_the_same_form_when_it_is_written() {
    let password = |action: &str, key: &str| {
        chosen(&step_page(
            &format!("{SITE}{action}"),
            true,
            vec![raw_field(key, "password", "current-password")],
        ))
    };
    let (Ok(before), Ok(same), Ok(elsewhere), Ok(another)) = (
        password("/in", "p"),
        password("/in", "p"),
        password("/other", "p"),
        password("/in", "q"),
    ) else {
        unreachable!("all four pages are filled")
    };
    assert_eq!(login::same_step(&before, &same), Ok(()));
    for after in [&elsewhere, &another] {
        assert_eq!(login::same_step(&before, after), Err("binding_changed"));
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
    login::choose_fill(&report, raw, &target())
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

/// `raw` with one member of the description set, or with `None` left out.
fn member(mut raw: Value, name: &str, value: Option<Value>) -> Value {
    if let Some(map) = raw.as_object_mut() {
        match value {
            Some(value) => map.insert(name.into(), value),
            None => map.remove(name),
        };
    }
    raw
}

fn not_offered(what: &str, raw: &Value) {
    assert_eq!(chosen(raw).map(|_| ()), Err("no_login_form"), "{what}");
}

#[test]
fn a_lost_password_or_new_password_page_is_not_a_user_name_step() {
    let wordpress = format!("{SITE}/wp-login.php?action=lostpassword");
    let field = vec![named("u", "text", "", "user_login")];
    not_offered("WordPress", &step_page(&wordpress, true, field));
    for path in ["/password/new", "/users/password", "/account/new"] {
        let field = vec![named("u", "text", "username", "username")];
        not_offered(path, &step_page(&format!("{SITE}{path}"), true, field));
    }
}

#[test]
fn a_form_with_a_text_area_or_unknown_controls_is_not_a_user_name_step() {
    let field = vec![named("u", "text", "", "username")];
    let raw = step_page(&format!("{SITE}/next"), true, field);
    assert!(chosen(&raw).is_ok());
    let holding = |display: &str| {
        let control = json!({ "formId": "form0", "tabIndex": 0, "box": { "width": 100, "height": 20 },
            "facts": { "display": display, "visibility": "visible", "opacity": "1", "ariaHidden": false } });
        member(raw.clone(), "otherControls", Some(json!([control])))
    };
    not_offered("visible text area", &holding("block"));
    assert!(chosen(&holding("none")).is_ok(), "a hidden response box");
    let unsaid = member(raw.clone(), "otherControls", Some(json!(["form0"])));
    not_offered("an entry that says nothing", &unsaid);
    not_offered("older page script", &member(raw, "otherControls", None));
}

#[test]
fn a_formless_user_name_is_held_to_the_address_of_the_page() {
    let field = raw_field("u", "text", "username");
    let raw = raw_page(vec![with(field, "/formId", "document")], json!([]));
    let at = |path: &str| {
        let address = json!(format!("{SITE}{path}"));
        member(raw.clone(), "address", Some(address))
    };
    assert!(chosen(&at("/login")).is_ok());
    // Where the person goes afterwards is not what this page is for.
    for back in [
        "https%3A%2F%2Fshop.example%2Fsearch%3Fq%3D1",
        "%2Fcontact",
        "/join",
    ] {
        assert!(
            chosen(&at(&format!("/login?hl=en&continue={back}"))).is_ok(),
            "{back}"
        );
    }
    for path in ["/signup", "/forgot", "/login?mode=signup&continue=%2Fhome"] {
        not_offered(path, &at(path));
    }
    not_offered("no address", &member(raw.clone(), "address", None));
}

/// `value` with the member at `pointer` set to `to`, or added when its parent has none.
fn set(mut value: Value, parent: &str, name: &str, to: Value) -> Value {
    if let Some(map) = value.pointer_mut(parent).and_then(Value::as_object_mut) {
        map.insert(name.into(), to);
    }
    value
}

fn password() -> Value {
    raw_field("p", "password", "current-password")
}

/// A first step like Google's: the identifier, and a password field beside it.
fn first_step(password: Value) -> Value {
    let user = named("u", "email", "username webauthn", "identifier");
    step_page(
        &format!("{SITE}/signin/identifier"),
        false,
        vec![user, password],
    )
}

#[test]
fn a_first_step_with_a_password_field_hidden_from_the_person_gets_the_name_alone() {
    let marked = set(password(), "/facts", "ariaHidden", json!(true));
    let hidden = [
        ("not displayed", with(password(), "/facts/display", "none")),
        ("invisible", with(password(), "/facts/visibility", "hidden")),
        ("no size", set(password(), "/box", "height", json!(0))),
        ("transparent", with(password(), "/facts/opacity", "0")),
        (
            "aria-hidden and out of the tab order",
            set(marked.clone(), "", "tabIndex", json!(-1)),
        ),
    ];
    for (what, field) in hidden {
        let raw = first_step(field);
        let Ok(login::Chosen::UserName(step)) = chosen(&raw) else {
            unreachable!("{what}: {:?}", chosen(&raw))
        };
        let write = page::user_name_write(&step, &raw, SITE, "sam");
        assert_eq!(
            write.get("steps"),
            Some(&json!([{ "fieldKey": "u", "value": "sam" }])),
            "{what}"
        );
    }
}

#[test]
fn a_password_field_within_the_persons_reach_means_no_user_name_step() {
    let marked = set(password(), "/facts", "ariaHidden", json!(true));
    let fields = [
        ("below the fold", set(password(), "/box", "y", json!(5000))),
        ("scrolled away", set(password(), "/box", "x", json!(-5000))),
        ("covered", with(password(), "/facts/hit", "other")),
        ("faint", with(password(), "/facts/opacity", "0.05")),
        ("aria-hidden, tab index not reported", marked.clone()),
        (
            "aria-hidden, still in the tab order",
            set(marked, "", "tabIndex", json!(0)),
        ),
    ];
    for (what, field) in fields {
        not_offered(what, &first_step(field));
    }
}

#[test]
fn a_hidden_password_field_that_shows_itself_stops_the_write() {
    let before = chosen(&first_step(with(password(), "/facts/display", "none")));
    let shown = chosen(&first_step(password()));
    let (Ok(before), Ok(shown)) = (before, shown) else {
        unreachable!("the step before, the password form after")
    };
    assert_eq!(login::same_step(&before, &shown), Err("binding_changed"));
    not_offered(
        "shown but covered",
        &first_step(with(password(), "/facts/hit", "other")),
    );
}

#[test]
fn the_name_of_a_name_step_comes_from_the_hosts_matches_for_the_chosen_item() {
    let found = json!({ "items": [{ "id": "i1", "username": "sam" }] });
    assert_eq!(
        wire::username_of(&found, "i1", 50),
        Ok(json!({ "username": "sam" }))
    );
    assert_eq!(wire::username_of(&found, "i2", 50), Err("no_match"));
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

#[test]
fn a_locked_app_takes_the_device_unlock_away_only_when_it_says_so() {
    let mut state = json!({ "lock": "open", "exists": true, "unlocked": false });
    assert_eq!(
        popup::view(&state, &1.into()),
        json!({ "kind": "appLocked" })
    );
    state["deviceUnlock"] = false.into();
    assert_eq!(
        popup::view(&state, &1.into()),
        json!({ "kind": "appLocked", "deviceUnlock": false })
    );
}
