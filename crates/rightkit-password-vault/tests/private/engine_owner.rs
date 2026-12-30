use super::super::adversarial_tests::{remove_temp_vault, setup_commands};
use super::*;

fn line(conn: u64) -> Caller<'static> {
    Caller {
        channel: Channel::Other,
        conn,
        peer: &NoPeer,
    }
}

#[test]
fn a_value_leaves_once_for_the_connection_the_window_approved() -> Result<(), JobError> {
    let (path, cmds, col) = setup_commands("owner-line");
    let save = |title: &str| {
        cmds.dispatch(
            "vault.save",
            &json!({ "collection": col, "kind": "login", "title": title, "username": "me",
                "origins": [], "fields": {}, "secrets": { "password": "made up" } }),
        )
    };
    let saved = save("Database")?;
    let item = text(&saved, "id")?;
    let ask =
        |conn: u64, method: &str, params: Value| cmds.dispatch_as(&line(conn), method, &params);
    let code = |r: JobResult<Value>| r.err().map(|e| e.code);
    let run = json!({ "action": "run", "program": "/bin/tool", "args": ["-v"], "refs": [
        { "collection": "Personal", "item": "Database", "field": "password" },
        { "item": "Database", "field": "username" } ] });
    let id = text(&ask(1, "vault.owner.request", run.clone())?, "request")?.to_string();
    let mine = json!({ "request": id });

    // Nothing before the owner decides, and only the window decides.
    assert_eq!(
        ask(1, "vault.owner.result", mine.clone())?,
        json!({ "state": "pending" })
    );
    let approve = json!({ "request": id, "approve": true });
    assert_eq!(
        code(ask(1, "vault.owner.decide", approve.clone())).as_deref(),
        Some("forbidden")
    );
    assert_eq!(
        code(ask(1, "vault.owner.pending", json!({}))).as_deref(),
        Some("forbidden")
    );
    let waiting = cmds.dispatch("vault.owner.pending", &json!({}))?;
    assert_eq!(
        waiting.pointer("/requests/0/program"),
        Some(&json!("/bin/tool"))
    );
    assert_eq!(
        waiting.pointer("/requests/0/wanted/0"),
        Some(
            &json!({ "item": item, "title": "Database", "username": "me", "collection": "Personal",
            "field": "password" })
        )
    );
    assert!(!waiting.to_string().contains("made up"));
    cmds.dispatch("vault.owner.decide", &approve)?;

    // Audit 021-1: an inject that writes a file shows the file and that it is overwritten.
    let file = std::env::temp_dir().join("out.env");
    let inject = json!({ "action": "inject", "target": file.to_str(), "overwrite": true,
        "refs": [{ "item": "Database", "field": "password" }] });
    ask(3, "vault.owner.request", inject)?;
    let named = cmds.dispatch("vault.owner.pending", &json!({}))?;
    assert_eq!(
        named.pointer("/requests/0/action"),
        Some(&json!("inject-file"))
    );
    assert_eq!(
        named.pointer("/requests/0/target"),
        Some(&json!(file.to_str()))
    );
    assert_eq!(named.pointer("/requests/0/overwrite"), Some(&json!(true)));
    let old = json!({ "action": "inject", "refs": [{ "item": "Database", "field": "password" }] });
    assert_eq!(
        code(ask(4, "vault.owner.request", old)).as_deref(),
        Some("invalid")
    );

    // Another connection gets nothing and does not use it up; the right one gets it once.
    let expired = json!({ "state": "expired" });
    assert_eq!(ask(2, "vault.owner.result", mine.clone())?, expired);
    assert_eq!(
        ask(1, "vault.owner.result", mine.clone())?,
        json!({ "state": "approved", "values": ["made up", "me"] })
    );
    assert_eq!(ask(1, "vault.owner.result", mine)?, expired);

    // Denied, dropped by a closed connection, dropped by a lock.
    let next = |conn: u64| -> JobResult<Value> {
        let made = ask(conn, "vault.owner.request", run.clone())?;
        Ok(json!({ "request": text(&made, "request")? }))
    };
    let refused = next(1)?;
    let deny = json!({ "request": text(&refused, "request")?, "approve": false });
    cmds.dispatch("vault.owner.decide", &deny)?;
    assert_eq!(
        ask(1, "vault.owner.result", refused)?,
        json!({ "state": "denied" })
    );
    let closed = next(3)?;
    if let Ok(mut requests) = cmds.owner.lock() {
        requests.connection_closed(3);
    }
    assert_eq!(ask(3, "vault.owner.result", closed)?, expired);
    let locked = next(1)?;
    cmds.dispatch("vault.lock", &json!({}))?;
    assert_eq!(
        code(ask(1, "vault.owner.result", locked)).as_deref(),
        Some("locked")
    );
    cmds.dispatch(
        "vault.unlock",
        &json!({ "password": "correct-horse-battery-staple" }),
    )?;
    let waiting = cmds.dispatch("vault.owner.pending", &json!({}))?;
    assert_eq!(waiting, json!({ "requests": [] }));

    // What the caller says cannot disguise itself, and only a run has arguments.
    let sly = json!({ "action": "run", "program": "/bin/\u{202e}loot", "args": ["a\nb"],
        "refs": [{ "item": "Database", "field": "password" }] });
    ask(4, "vault.owner.request", sly)?;
    let waiting = cmds.dispatch("vault.owner.pending", &json!({}))?;
    assert_eq!(
        waiting.pointer("/requests/0/program"),
        Some(&json!("/bin/\\u{202e}loot"))
    );
    assert_eq!(
        waiting.pointer("/requests/0/args/0"),
        Some(&json!("a\\u{a}b"))
    );
    let read = json!({ "action": "read", "args": ["x"],
        "refs": [{ "item": "Database", "field": "password" }] });
    assert_eq!(
        code(ask(5, "vault.owner.request", read)).as_deref(),
        Some("invalid")
    );

    // A name two items share is refused, not guessed; so is an unknown field; the window has no use for the line.
    for seed in ["totp_seed", "hotp_seed", "attachment.x"] {
        let asked = json!({ "action": "read", "refs": [{ "item": "Database", "field": seed }] });
        assert_eq!(
            code(ask(6, "vault.owner.request", asked)).as_deref(),
            Some("not_revealable")
        );
    }

    save("Database")?;
    assert_eq!(
        code(ask(1, "vault.owner.request", run.clone())).as_deref(),
        Some("ambiguous")
    );
    save("Single")?;
    let unknown = json!({ "action": "read", "refs": [{ "item": "Single", "field": "pin" }] });
    assert_eq!(
        code(ask(1, "vault.owner.request", unknown)).as_deref(),
        Some("not_found")
    );
    assert_eq!(
        code(cmds.dispatch("vault.owner.request", &run)).as_deref(),
        Some("forbidden")
    );
    remove_temp_vault(&path);
    Ok(())
}

#[test]
fn a_request_expires_and_the_queue_is_bounded() -> Result<(), JobError> {
    let (path, cmds, col) = setup_commands("owner-expiry");
    cmds.dispatch(
        "vault.save",
        &json!({ "collection": col, "kind": "login", "title": "One", "origins": [],
            "fields": {}, "secrets": { "password": "made up" } }),
    )?;
    let slot = cmds
        .vault
        .lock()
        .map_err(|_| refuse("engine", "poisoned"))?;
    let vault = slot.as_ref().ok_or_else(|| refuse("engine", "no vault"))?;
    let mut queue = Requests::default();
    let read = json!({ "action": "read", "refs": [{ "item": "One", "field": "password" }] });
    let mut ask = |conn: u64, method: &str, params: &Value, now: u64| {
        call(&mut queue, vault, &line(conn), method, params, now)
    };
    let made = ask(1, "vault.owner.request", &read, 1000)?;
    let id = text(&made, "request")?;
    ask(
        1,
        "vault.owner.decide",
        &json!({ "request": id, "approve": true }),
        1001,
    )?;
    assert_eq!(
        ask(
            1,
            "vault.owner.result",
            &json!({ "request": id }),
            1000 + REQUEST_SECONDS
        )?,
        json!({ "state": "expired" })
    );
    let busy = |r: JobResult<Value>| r.err().is_some_and(|e| e.code == "busy");
    for conn in 0..4 {
        for _ in 0..MAX_PER_CONNECTION {
            ask(conn, "vault.owner.request", &read, 2000)?;
        }
        assert!(busy(ask(conn, "vault.owner.request", &read, 2000)));
    }
    assert!(busy(ask(9, "vault.owner.request", &read, 2000)));
    ask(9, "vault.owner.request", &read, 2000 + REQUEST_SECONDS)?;
    drop(slot);
    remove_temp_vault(&path);
    Ok(())
}
