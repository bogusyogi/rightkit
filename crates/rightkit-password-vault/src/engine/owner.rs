//! What the window must approve one request at a time: named secrets for the command line, a card or address for a page.
//!
//! Any process of the same user can start the command-line program, an agent's shell included, so being that program
//! proves nothing about who asked. `vault.owner.request` therefore reveals nothing: it names the action, the fields and,
//! for a run, the program. The window shows it (`vault.owner.pending`) and only the window answers
//! (`vault.owner.decide`). An approval is for that one request on that one connection and gives its values once.
//! Requests live in memory for [`REQUEST_SECONDS`] and are dropped when the vault locks or the connection closes.
//!
//! `program` and `args` are what the caller says it will run. The engine cannot check them; the window must say so.
//! Control and direction-changing characters in them are shown escaped, so the text cannot disguise itself.
//!
//! The browser extension's host is in the same position: any process of the user can start it and name any page. A
//! login's password is bound to its saved site, but a card or an identity belongs to none, so [`consent`] puts each of
//! those fills to the window too. The extension asks again until it is answered.

use super::*;

/// The command line's own methods. No other channel may call them.
pub(super) const CALLER_METHODS: &[&str] = &[
    "vault.owner.request",
    "vault.owner.result",
    "vault.owner.cancel",
];
/// The window's side.
pub(super) const WINDOW_METHODS: &[&str] = &["vault.owner.pending", "vault.owner.decide"];

pub(super) const REQUEST_SECONDS: u64 = 120;
const MAX_WAITING: usize = 8;
/// The most one connection may have waiting, so one program cannot take every place.
const MAX_PER_CONNECTION: usize = 2;
const MAX_REFS: usize = 100;
const MAX_ARGS: usize = 256;
const MAX_TEXT_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Waiting,
    Approved,
    Denied,
}

#[derive(Clone)]
pub(super) struct Wanted {
    pub(super) item: String,
    pub(super) title: String,
    pub(super) username: Option<String>,
    pub(super) collection: String,
    pub(super) field: String,
}

struct Request {
    id: String,
    conn: u64,
    action: String,
    program: Option<String>,
    args: Vec<String>,
    /// The page a card or address is for. The command line has none.
    origin: Option<String>,
    /// The file an inject writes, and whether what is there is overwritten.
    target: Option<(String, bool)>,
    wanted: Vec<Wanted>,
    at: u64,
    state: State,
    /// The extension session this asks for. The command line's requests have none.
    session: Option<[u8; 32]>,
    /// `code`, `card` or `address`, for a request of the extension.
    kind: &'static str,
}

/// One request of the extension, as a locked window may see it: nothing of the item.
pub(super) struct FromExtension {
    pub(super) id: String,
    pub(super) session: [u8; 32],
    pub(super) kind: &'static str,
    pub(super) site: String,
    pub(super) expires_in: u64,
}

#[derive(Default)]
pub(super) struct Requests(Vec<Request>);

impl Requests {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    #[cfg(any(feature = "broker", test))]
    pub(super) fn connection_closed(&mut self, conn: u64) {
        self.0.retain(|r| r.conn != conn);
    }

    /// What the extension is waiting on the person for.
    pub(super) fn extension_waits(&mut self, now: u64) -> Vec<FromExtension> {
        self.drop_expired(now);
        self.0
            .iter()
            .filter(|r| r.state == State::Waiting)
            .filter_map(|r| {
                Some(FromExtension {
                    id: r.id.clone(),
                    session: r.session?,
                    kind: r.kind,
                    site: r.origin.clone().unwrap_or_default(),
                    expires_in: REQUEST_SECONDS.saturating_sub(now.saturating_sub(r.at)),
                })
            })
            .collect()
    }

    /// Answers one request made by one of the `open` sessions, and no other.
    pub(super) fn decide_from_extension(
        &mut self,
        id: &str,
        approve: bool,
        open: &[[u8; 32]],
        now: u64,
    ) -> JobResult<()> {
        self.drop_expired(now);
        let found = self
            .0
            .iter_mut()
            .find(|r| {
                r.id == id
                    && r.state == State::Waiting
                    && r.session.is_some_and(|session| open.contains(&session))
            })
            .ok_or_else(|| refuse("not_found", "that request is no longer waiting"))?;
        found.state = if approve {
            State::Approved
        } else {
            State::Denied
        };
        Ok(())
    }

    fn drop_expired(&mut self, now: u64) {
        self.0
            .retain(|r| now.saturating_sub(r.at) < REQUEST_SECONDS && now >= r.at);
    }

    fn check_room(&self, conn: u64) -> JobResult<()> {
        let mine = self.0.iter().filter(|r| r.conn == conn).count();
        if self.0.len() >= MAX_WAITING || mine >= MAX_PER_CONNECTION {
            return Err(refuse(
                "busy",
                "too many requests are waiting for the owner",
            ));
        }
        Ok(())
    }

    fn position(&self, id: &str, conn: Option<u64>) -> Option<usize> {
        self.0
            .iter()
            .position(|r| r.id == id && conn.is_none_or(|conn| r.conn == conn))
    }
}

pub(super) fn call(
    requests: &mut Requests,
    vault: &Vault,
    caller: &Caller<'_>,
    method: &str,
    params: &Value,
    now: u64,
) -> JobResult<Value> {
    if !vault.is_unlocked() {
        return Err(vault_error(Error::Locked));
    }
    requests.drop_expired(now);
    match method {
        "vault.owner.request" => request(requests, vault, caller.conn, params, now),
        "vault.owner.result" => result(requests, vault, caller.conn, params, now),
        "vault.owner.cancel" => {
            if let Some(at) = requests.position(text(params, "request")?, Some(caller.conn)) {
                requests.0.remove(at);
            }
            Ok(json!({}))
        }
        "vault.owner.pending" => Ok(json!({
            "requests": requests.0.iter().filter(|r| r.state == State::Waiting).map(|r| shown(r, now)).collect::<Vec<_>>()
        })),
        _ => {
            let approve = params
                .get("approve")
                .and_then(Value::as_bool)
                .ok_or_else(|| refuse("invalid", "`approve` must be true or false"))?;
            let found = requests
                .position(text(params, "request")?, None)
                .and_then(|at| requests.0.get_mut(at))
                .filter(|r| r.state == State::Waiting)
                .ok_or_else(|| refuse("not_found", "that request is no longer waiting"))?;
            found.state = if approve {
                State::Approved
            } else {
                State::Denied
            };
            Ok(json!({ "approved": approve }))
        }
    }
}

fn shown(request: &Request, now: u64) -> Value {
    let wanted: Vec<Value> = request
        .wanted
        .iter()
        .map(|w| {
            json!({ "item": w.item, "title": w.title, "username": w.username, "collection": w.collection,
                "field": w.field })
        })
        .collect();
    let target = request.target.as_ref();
    json!({
        "target": target.map(|(path, _)| path),
        "overwrite": target.map(|(_, overwrite)| overwrite),
        "request": request.id,
        "action": request.action,
        "program": request.program,
        "args": request.args,
        "origin": request.origin,
        "wanted": wanted,
        "expires_in": REQUEST_SECONDS.saturating_sub(now.saturating_sub(request.at)),
    })
}

/// `text` with every character that could hide or reorder what is shown written as its code.
fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let hidden = matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
        if c.is_control() || hidden {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether the window has approved filling `wanted` on `origin` for connection `conn`. The first ask puts it to the
/// window and answers `approval_pending`; asking again gives the decision once. The approval covers exactly these fields.
pub(super) fn consent(
    requests: &mut Requests,
    conn: u64,
    origin: &str,
    wanted: &[Wanted],
    kind: &'static str,
    now: u64,
) -> JobResult<()> {
    requests.drop_expired(now);
    let session = super::surfaces::serving_now().and_then(|who| who.session);
    let same = |r: &Request| {
        r.conn == conn
            && r.session == session
            && r.origin.as_deref() == Some(origin)
            && r.wanted.len() == wanted.len()
            && r.wanted
                .iter()
                .zip(wanted)
                .all(|(a, b)| a.item == b.item && a.field == b.field)
    };
    let pending = || {
        refuse(
            "approval_pending",
            "the owner has not answered in the window yet",
        )
    };
    if let Some(at) = requests.0.iter().position(same) {
        return match requests.0.get(at).map(|r| r.state) {
            Some(State::Approved) => {
                requests.0.remove(at);
                Ok(())
            }
            Some(State::Denied) => {
                requests.0.remove(at);
                Err(refuse("denied", "the owner refused"))
            }
            _ => Err(pending()),
        };
    }
    requests.check_room(conn)?;
    requests.0.push(Request {
        id: crate::secret::random_id("own_").map_err(vault_error)?,
        conn,
        action: "fill".to_string(),
        program: None,
        args: Vec::new(),
        origin: Some(origin.to_string()),
        target: None,
        wanted: wanted.to_vec(),
        at: now,
        state: State::Waiting,
        session,
        kind,
    });
    Err(pending())
}

fn request(
    requests: &mut Requests,
    vault: &Vault,
    conn: u64,
    params: &Value,
    now: u64,
) -> JobResult<Value> {
    let action = text(params, "action")?;
    let program = records::optional_text(params, "program")?;
    if !matches!(action, "read" | "run" | "inject") || (action == "run") != program.is_some() {
        return Err(refuse("invalid", "`action` and `program` do not agree"));
    }
    let args = records::optional_list(params, "args")?.unwrap_or_default();
    if (action != "run" && !args.is_empty()) || args.len() > MAX_ARGS {
        return Err(refuse(
            "invalid",
            "`args` belong to `run`, up to 256 of them",
        ));
    }
    // An older client sends no `target` and writes a file after an approval that cannot name it.
    if action == "inject" && params.get("target").is_none() {
        return Err(refuse(
            "invalid",
            "`inject` needs `target`: the file it writes, or null to print",
        ));
    }
    let target = records::optional_text(params, "target")?;
    if target
        .as_deref()
        .is_some_and(|path| action != "inject" || !std::path::Path::new(path).is_absolute())
    {
        return Err(refuse(
            "invalid",
            "`target` is the absolute path an `inject` writes",
        ));
    }
    let overwrite = params.get("overwrite").and_then(Value::as_bool) == Some(true);
    let said: usize = program
        .iter()
        .chain(&args)
        .chain(&target)
        .map(String::len)
        .sum();
    if said > MAX_TEXT_BYTES {
        return Err(refuse("invalid", "the command is too long to show"));
    }
    let refs = params
        .get("refs")
        .and_then(Value::as_array)
        .filter(|refs| !refs.is_empty() && refs.len() <= MAX_REFS)
        .ok_or_else(|| refuse("invalid", "`refs` must name 1 to 100 fields"))?;
    requests.check_room(conn)?;
    let hidden = agent_collection_id(vault)?;
    let collections = vault.collections().map_err(vault_error)?;
    let items: Vec<ItemSummary> = vault
        .list()
        .map_err(vault_error)?
        .into_iter()
        .filter(|item| hidden.as_deref() != Some(item.collection.as_str()))
        .collect();
    let name_of = |id: &str| {
        collections
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .unwrap_or_default()
    };
    let mut wanted = Vec::with_capacity(refs.len());
    for named in refs {
        let within = records::optional_text(named, "collection")?;
        let (item, field) = (text(named, "item")?, text(named, "field")?);
        // `totp` asks for the current code; the seeds and attachment keys leave on no path, approved or not.
        if field != TOTP {
            refuse_unrevealable(field)?;
        }
        let mut found = items.iter().filter(|i| {
            (i.id == item || i.title == item)
                && within
                    .as_deref()
                    .is_none_or(|c| i.collection == c || name_of(&i.collection) == c)
        });
        let one = found
            .next()
            .ok_or_else(|| refuse("not_found", "no item has that name"))?;
        if found.next().is_some() {
            return Err(refuse("ambiguous", "more than one item has that name"));
        }
        if !has_field(one, field) {
            return Err(refuse("not_found", "the item has no such field"));
        }
        wanted.push(Wanted {
            item: one.id.clone(),
            title: one.title.clone(),
            username: one.username.clone(),
            collection: name_of(&one.collection),
            field: field.to_string(),
        });
    }
    let id = crate::secret::random_id("own_").map_err(vault_error)?;
    requests.0.push(Request {
        id: id.clone(),
        conn,
        // A write to a file is its own action, so a window that cannot name the file cannot allow it.
        action: if target.is_some() {
            "inject-file".to_string()
        } else {
            action.to_string()
        },
        program: program.as_deref().map(visible),
        args: args.iter().map(|arg| visible(arg)).collect(),
        origin: None,
        target: target.as_deref().map(|path| (visible(path), overwrite)),
        wanted,
        at: now,
        state: State::Waiting,
        session: None,
        kind: "",
    });
    Ok(json!({ "request": id, "expires_in": REQUEST_SECONDS, "names_target": target.is_some() }))
}

const TOTP: &str = "totp";
const TOTP_SEEDS: [&str; 2] = ["totp_seed", "totp"];

fn is_secret(item: &ItemSummary, field: &str) -> bool {
    item.secret_fields.iter().any(|f| f == field)
}

fn has_field(item: &ItemSummary, field: &str) -> bool {
    match field {
        TOTP => TOTP_SEEDS.iter().any(|seed| is_secret(item, seed)),
        "username" => item.username.is_some(),
        _ => is_secret(item, field) || item.fields.contains_key(field),
    }
}

fn result(
    requests: &mut Requests,
    vault: &Vault,
    conn: u64,
    params: &Value,
    now: u64,
) -> JobResult<Value> {
    // A request that expired, was never made or belongs to another connection answers the same.
    let Some(at) = requests.position(text(params, "request")?, Some(conn)) else {
        return Ok(json!({ "state": "expired" }));
    };
    if requests
        .0
        .get(at)
        .is_some_and(|r| r.state == State::Waiting)
    {
        return Ok(json!({ "state": "pending" }));
    }
    // Taken out before anything is read: an approval is used once, whatever happens next.
    let request = requests.0.remove(at);
    if request.state != State::Approved {
        return Ok(json!({ "state": "denied" }));
    }
    let hidden = agent_collection_id(vault)?;
    let mut values = Vec::with_capacity(request.wanted.len());
    for wanted in &request.wanted {
        let item = vault.get(&wanted.item).map_err(vault_error)?;
        if hidden.as_deref() == Some(item.collection.as_str()) {
            return Err(reserved_item());
        }
        let value = match wanted.field.as_str() {
            TOTP => vault.totp(&item.id, now).map_err(vault_error)?.code,
            "username" => item.username.unwrap_or_default(),
            field if is_secret(&item, field) => {
                let secret = vault.reveal(&item.id, field).map_err(vault_error)?;
                secret.expose().to_string()
            }
            field => item
                .fields
                .get(field)
                .cloned()
                .ok_or_else(|| refuse("not_found", "the item has no such field"))?,
        };
        values.push(Value::String(value));
    }
    Ok(json!({ "state": "approved", "values": values }))
}

#[cfg(test)]
mod tests {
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
        let old =
            json!({ "action": "inject", "refs": [{ "item": "Database", "field": "password" }] });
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
            let asked =
                json!({ "action": "read", "refs": [{ "item": "Database", "field": seed }] });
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
}
