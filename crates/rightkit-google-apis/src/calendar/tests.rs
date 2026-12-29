use super::*;
use serde_json::from_str;

fn make_event_json(extra: &str) -> String {
    // Only prepend the comma when there's an extra field, else the empty
    // case leaves a trailing comma (invalid JSON).
    let tail = if extra.trim().is_empty() {
        String::new()
    } else {
        format!(",\n                {extra}")
    };
    format!(
        r#"{{
                "id": "evt123",
                "summary": "Team Standup",
                "description": "Daily sync",
                "location": "Room 1",
                "htmlLink": "https://calendar.google.com/event?eid=xxx",
                "start": {{ "dateTime": "2026-05-23T09:00:00+05:30", "timeZone": "Asia/Kolkata" }},
                "end":   {{ "dateTime": "2026-05-23T09:30:00+05:30", "timeZone": "Asia/Kolkata" }}{tail}
            }}"#
    )
}

// --- meet_link extraction -------------------------------------------------

#[test]
fn meet_link_extracted_from_video_entry_point() {
    let json = make_event_json(
        r#"
            "conferenceData": {
                "entryPoints": [
                    { "entryPointType": "phone", "uri": "tel:+1234567890" },
                    { "entryPointType": "video", "uri": "https://meet.google.com/abc-defg-hij" }
                ]
            }
            "#,
    );
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "primary");
    assert_eq!(ev.meet_link, "https://meet.google.com/abc-defg-hij");
}

#[test]
fn meet_link_empty_when_only_phone_entry_point() {
    let json = make_event_json(
        r#"
            "conferenceData": {
                "entryPoints": [
                    { "entryPointType": "phone", "uri": "tel:+1" }
                ]
            }
            "#,
    );
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "primary");
    assert_eq!(ev.meet_link, "");
}

// --- my_response ---------------------------------------------------------

#[test]
fn my_response_from_self_attendee() {
    let json = make_event_json(
        r#"
            "attendees": [
                { "email": "alice@example.com", "responseStatus": "accepted", "self": false },
                { "email": "me@example.com",    "responseStatus": "tentative", "self": true }
            ]
            "#,
    );
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "primary");
    assert_eq!(ev.my_response, "tentative");
}

#[test]
fn my_response_empty_when_not_attendee() {
    let json = make_event_json(
        r#"
            "attendees": [
                { "email": "alice@example.com", "responseStatus": "accepted", "self": false }
            ]
            "#,
    );
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "primary");
    assert_eq!(ev.my_response, "");
}

// --- all_day detection ---------------------------------------------------

#[test]
fn all_day_event_uses_date_field() {
    let json = r#"{
            "id": "allday1",
            "summary": "Holiday",
            "start": { "date": "2026-12-25" },
            "end":   { "date": "2026-12-26" }
        }"#;
    let raw: RawEvent = from_str(json).unwrap();
    let ev = parse_event(raw, "primary");
    assert!(ev.all_day);
    assert_eq!(ev.start, "2026-12-25");
    assert_eq!(ev.end, "2026-12-26");
}

#[test]
fn timed_event_is_not_all_day() {
    let json = make_event_json("");
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "primary");
    assert!(!ev.all_day);
}

// --- is_recurring --------------------------------------------------------

#[test]
fn is_recurring_true_when_recurring_event_id_present() {
    let json = make_event_json(r#""recurringEventId": "base_event_id""#);
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "cal_work");
    assert!(ev.is_recurring);
    assert_eq!(ev.calendar_id, "cal_work");
}

#[test]
fn is_recurring_false_for_standalone_event() {
    let json = make_event_json("");
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "primary");
    assert!(!ev.is_recurring);
}

// --- attendees list ------------------------------------------------------

#[test]
fn attendees_list_mapped_correctly() {
    let json = make_event_json(
        r#"
            "attendees": [
                { "email": "a@x.com", "responseStatus": "accepted",  "self": false },
                { "email": "b@x.com", "responseStatus": "declined",  "self": false },
                { "email": "me@x.com","responseStatus": "needsAction","self": true  }
            ]
            "#,
    );
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "primary");
    assert_eq!(ev.attendees.len(), 3);
    assert_eq!(ev.attendees[1].response_status, "declined");
    assert_eq!(ev.my_response, "needsAction");
}

// --- organizer -----------------------------------------------------------

#[test]
fn organizer_email_extracted() {
    let json = make_event_json(r#""organizer": { "email": "boss@corp.com" }"#);
    let raw: RawEvent = from_str(&json).unwrap();
    let ev = parse_event(raw, "primary");
    assert_eq!(ev.organizer, "boss@corp.com");
}

// --- event_body helper ---------------------------------------------------

#[test]
fn event_body_timed_has_date_time_blocks() {
    let ev = EventInput {
        summary: "Sync".into(),
        description: String::new(),
        location: String::new(),
        start_rfc3339: "2026-05-23T10:00:00+05:30".into(),
        end_rfc3339: "2026-05-23T11:00:00+05:30".into(),
        all_day: false,
        time_zone: "Asia/Kolkata".into(),
        attendees: vec![],
        reminder_minutes: None,
        add_meet: false,
        recurrence: None,
    };
    let body = event_body(&ev, false);
    assert!(body["start"]["dateTime"].is_string());
    assert!(body["start"].get("date").is_none());
}

#[test]
fn event_body_all_day_uses_date_keys() {
    let ev = EventInput {
        summary: "Day Off".into(),
        description: String::new(),
        location: String::new(),
        start_rfc3339: "2026-05-25".into(),
        end_rfc3339: "2026-05-26".into(),
        all_day: true,
        time_zone: "UTC".into(),
        attendees: vec![],
        reminder_minutes: None,
        add_meet: false,
        recurrence: None,
    };
    let body = event_body(&ev, false);
    assert!(body["start"]["date"].is_string());
    assert!(body["start"].get("dateTime").is_none());
}

#[test]
fn event_body_meet_creates_conference_data() {
    let ev = EventInput {
        summary: "Meeting".into(),
        description: String::new(),
        location: String::new(),
        start_rfc3339: "2026-05-23T14:00:00Z".into(),
        end_rfc3339: "2026-05-23T15:00:00Z".into(),
        all_day: false,
        time_zone: "UTC".into(),
        attendees: vec!["guest@example.com".into()],
        reminder_minutes: Some(10),
        add_meet: true,
        recurrence: None,
    };
    let body = event_body(&ev, true);
    let cd = &body["conferenceData"];
    assert!(cd.is_object(), "conferenceData missing");
    let req_id = cd["createRequest"]["requestId"].as_str().unwrap_or("");
    assert_eq!(
        req_id.len(),
        16,
        "requestId should be 16 hex chars, got {req_id}"
    );
    let reminder_mins = body["reminders"]["overrides"][0]["minutes"]
        .as_i64()
        .unwrap_or(0);
    assert_eq!(reminder_mins, 10);
}

#[test]
fn event_body_no_meet_has_no_conference_data() {
    let ev = EventInput {
        summary: "Quick call".into(),
        description: String::new(),
        location: String::new(),
        start_rfc3339: "2026-05-23T14:00:00Z".into(),
        end_rfc3339: "2026-05-23T15:00:00Z".into(),
        all_day: false,
        time_zone: "UTC".into(),
        attendees: vec![],
        reminder_minutes: None,
        add_meet: false,
        recurrence: None,
    };
    let body = event_body(&ev, false);
    assert!(
        body.get("conferenceData").is_none(),
        "conferenceData should be absent"
    );
}

#[test]
fn event_body_recurrence_included_as_array() {
    let ev = EventInput {
        summary: "Weekly".into(),
        description: String::new(),
        location: String::new(),
        start_rfc3339: "2026-05-23T10:00:00Z".into(),
        end_rfc3339: "2026-05-23T11:00:00Z".into(),
        all_day: false,
        time_zone: "UTC".into(),
        attendees: vec![],
        reminder_minutes: None,
        add_meet: false,
        recurrence: Some("RRULE:FREQ=WEEKLY;COUNT=10".into()),
    };
    let body = event_body(&ev, false);
    let rrule = body["recurrence"][0].as_str().unwrap_or("");
    assert_eq!(rrule, "RRULE:FREQ=WEEKLY;COUNT=10");
}

// --- series truncation (delete this + following) -------------------------
#[test]
fn rrule_with_until_replaces_count_and_until() {
    // COUNT dropped, UNTIL set.
    assert_eq!(
        rrule_with_until("RRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=10", "20260520T235959Z"),
        "RRULE:FREQ=WEEKLY;BYDAY=MO;UNTIL=20260520T235959Z"
    );
    // existing UNTIL replaced, FREQ kept, accepts no RRULE: prefix.
    assert_eq!(
        rrule_with_until("FREQ=DAILY;UNTIL=20990101T000000Z", "20260520T235959Z"),
        "RRULE:FREQ=DAILY;UNTIL=20260520T235959Z"
    );
}

#[test]
fn until_before_timed_and_all_day() {
    // timed: one second earlier, UTC basic.
    assert_eq!(
        until_before("2026-05-21T10:00:00Z").unwrap(),
        "20260521T095959Z"
    );
    // all-day: the day before, date basic.
    assert_eq!(until_before("2026-05-21").unwrap(), "20260520");
    // Offsets are normalised to UTC; a month boundary steps back correctly.
    assert_eq!(
        until_before("2026-05-21T10:00:00+05:30").unwrap(),
        "20260521T042959Z"
    );
    assert_eq!(until_before("2026-03-01").unwrap(), "20260228");
}

#[test]
fn until_before_rejects_malformed_starts() {
    for bad in [
        "",
        "2026-13-01",
        "2026-5-21",
        "2026-05-21x",
        "2026-05-21T25:00:00Z",
    ] {
        assert!(until_before(bad).is_err(), "{bad:?} must be rejected");
    }
}

// --- random_hex_id -------------------------------------------------------

#[test]
fn random_hex_id_is_16_lowercase_hex_chars() {
    let id = random_hex_id();
    assert_eq!(id.len(), 16, "expected 16 chars, got {id}");
    assert!(
        id.chars().all(|c| c.is_ascii_hexdigit()),
        "non-hex char in {id}"
    );
}

#[test]
fn random_hex_id_varies() {
    let a = random_hex_id();
    let b = random_hex_id();
    // Statistically safe: 2^64 collision probability ≈ 0.
    assert_ne!(a, b, "two random IDs should differ");
}

// --- edits send only what changed ----------------------------------------

fn edit(patch: Value) -> EventPatch {
    serde_json::from_value(patch).unwrap()
}

#[test]
fn an_edit_of_the_title_sends_the_title_only() {
    let patch = edit(json!({ "summary": "New title" }));
    assert!(!patch.needs_current());
    let body = patch::patch_body(&patch, &Value::Null).unwrap();
    assert_eq!(body, json!({ "summary": "New title" }));
}

#[test]
fn an_emptied_field_is_sent_empty_and_an_untouched_edit_is_empty() {
    let patch = edit(json!({ "location": "" }));
    assert!(!patch.is_empty());
    assert_eq!(
        patch::patch_body(&patch, &Value::Null).unwrap(),
        json!({ "location": "" })
    );
    assert!(edit(json!({})).is_empty());
    assert!(edit(json!({ "allDay": true, "timeZone": "UTC" })).is_empty());
}

#[test]
fn a_whole_event_with_its_guest_list_is_refused_as_an_edit() {
    let whole = json!({ "summary": "x", "attendees": ["a@x.com"] });
    assert!(serde_json::from_value::<EventPatch>(whole).is_err());
}

#[test]
fn a_changed_guest_list_keeps_the_answers_and_later_guests() {
    let current = json!({ "attendees": [
        { "email": "me@x.com", "self": true, "responseStatus": "accepted" },
        { "email": "Bob@x.com", "responseStatus": "declined", "comment": "away" },
        { "email": "carol@x.com", "responseStatus": "tentative" },
    ]});
    let patch = edit(json!({
        "addAttendees": ["dan@x.com", "bob@x.com"], "removeAttendees": ["Carol@x.com"]
    }));
    assert!(patch.needs_current());
    assert_eq!(
        patch::patch_body(&patch, &current).unwrap(),
        json!({ "attendees": [
            { "email": "me@x.com", "self": true, "responseStatus": "accepted" },
            { "email": "Bob@x.com", "responseStatus": "declined", "comment": "away" },
            { "email": "dan@x.com" },
        ]})
    );
}

#[test]
fn a_switch_between_all_day_and_set_times_clears_the_other_form() {
    let body = |patch| patch::patch_body(&edit(patch), &Value::Null).unwrap();
    assert_eq!(
        body(json!({ "startRfc3339": "2026-05-23", "allDay": true, "timeZone": "Asia/Kolkata" })),
        json!({ "start": { "date": "2026-05-23", "dateTime": null, "timeZone": null } })
    );
    assert_eq!(
        body(json!({ "endRfc3339": "2026-05-23T05:30:00.000Z", "timeZone": "Asia/Kolkata" })),
        json!({ "end": {
            "dateTime": "2026-05-23T05:30:00.000Z", "date": null, "timeZone": "Asia/Kolkata"
        }})
    );
}

fn weekly(rule: &str) -> Value {
    json!({
        "start": { "dateTime": "2026-01-05T10:00:00+01:00", "timeZone": "Europe/Berlin" },
        "end": { "dateTime": "2026-01-05T11:00:00+01:00", "timeZone": "Europe/Berlin" },
        "recurrence": [rule],
        "attendees": [{ "email": "me@x.com" }],
    })
}

#[test]
fn a_series_moves_by_the_clock_on_the_wall_and_keeps_its_first_date() {
    let series = weekly("RRULE:FREQ=DAILY");
    let hour = edit(json!({ "series": { "startShift": 3600, "endShift": 3600 } }));
    assert!(hour.needs_current() && !hour.is_empty());
    assert_eq!(
        patch::patch_body(&hour, &series).unwrap(),
        json!({
            "start": { "dateTime": "2026-01-05T11:00:00", "timeZone": "Europe/Berlin" },
            "end": { "dateTime": "2026-01-05T12:00:00", "timeZone": "Europe/Berlin" },
        })
    );
    // Over the start of summer time: still ten o'clock.
    let days = edit(json!({ "series": { "startShift": 90 * 86_400, "endShift": 90 * 86_400 } }));
    let body = patch::patch_body(&days, &series).unwrap();
    assert_eq!(body["start"]["dateTime"], "2026-04-05T10:00:00");
}

#[test]
fn a_series_is_refused_what_it_cannot_do() {
    let series = weekly("RRULE:FREQ=WEEKLY;BYDAY=MO");
    let refused = |patch| patch::patch_body(&edit(patch), &series).is_err();
    let day = json!({ "startShift": 86_400, "endShift": 86_400 });
    assert!(refused(json!({ "series": day })));
    assert!(!refused(
        json!({ "series": day, "recurrence": "RRULE:FREQ=WEEKLY;BYDAY=TU" })
    ));
    assert!(refused(
        json!({ "series": { "endShift": 86_400 }, "allDay": true })
    ));
    assert!(refused(
        json!({ "series": {}, "removeAttendees": ["guest-of-one-event@x.com"] })
    ));
    assert!(!refused(json!({ "removeAttendees": ["gone@x.com"] })));
    assert_eq!(
        patch::patch_body(
            &edit(json!({ "series": {}, "summary": "New" })),
            &Value::Null
        )
        .unwrap(),
        json!({ "summary": "New" })
    );
}

#[test]
fn a_meet_link_and_a_reminder_are_sent_only_when_asked_for() {
    let body = |patch| patch::patch_body(&edit(patch), &Value::Null).unwrap();
    assert_eq!(
        body(json!({ "addMeet": false })),
        json!({ "conferenceData": null })
    );
    assert!(body(json!({ "addMeet": true }))["conferenceData"]["createRequest"].is_object());
    assert_eq!(
        body(json!({ "reminderMinutes": 5 })),
        json!({ "reminders": {
            "useDefault": false, "overrides": [{ "method": "popup", "minutes": 5 }]
        }})
    );
}

#[test]
fn cancelled_events_and_show_deleted_query_are_propagated() {
    let live_query = event_list_query("2026-06-01T00:00:00Z", "2026-06-30T00:00:00Z", false);
    assert!(!live_query.iter().any(|(k, _)| *k == "showDeleted"));

    let with_deleted_query = event_list_query("2026-06-01T00:00:00Z", "2026-06-30T00:00:00Z", true);
    assert!(with_deleted_query
        .iter()
        .any(|(k, v)| *k == "showDeleted" && v == "true"));

    let confirmed: RawEvent = from_str(&make_event_json(r#""status": "confirmed""#)).unwrap();
    let (ev, cancelled) = parse_event_with_cancelled(confirmed, "primary");
    assert_eq!(ev.id, "evt123");
    assert!(!cancelled);

    let cancelled_full: RawEvent = from_str(&make_event_json(r#""status": "cancelled""#)).unwrap();
    let (ev, cancelled) = parse_event_with_cancelled(cancelled_full, "primary");
    assert_eq!(ev.id, "evt123");
    assert!(cancelled);

    let cancelled_stub: RawEvent =
        from_str(r#"{"id": "evt_deleted", "status": "cancelled"}"#).unwrap();
    let (ev, cancelled) = parse_event_with_cancelled(cancelled_stub, "cal_work");
    assert_eq!(ev.id, "evt_deleted");
    assert_eq!(ev.calendar_id, "cal_work");
    assert!(cancelled);
}
