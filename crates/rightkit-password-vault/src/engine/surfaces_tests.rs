use std::path::PathBuf;
use std::sync::atomic::AtomicU64;

use super::*;

const PASSWORD: &str = "correct-horse-battery-staple";
const MINUTE: Duration = Duration::from_secs(60);
const IDLE: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
struct Keys(Mutex<Option<u8>>);

impl DeviceKeyStore for Keys {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(None)
    }
    fn save(&self, _key: &[u8]) -> Result<(), String> {
        Ok(())
    }
    fn save_keep_unlocked(&self, value: u8) -> Result<(), String> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
        Ok(())
    }
}

struct Setup {
    dir: PathBuf,
    commands: VaultCommands,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _removed = std::fs::remove_dir_all(&self.dir).is_ok();
    }
}

/// A new vault, with the window open.
fn setup() -> JobResult<Setup> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rkpv-surfaces-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _made = std::fs::create_dir_all(&dir);
    let commands = VaultCommands::new(
        dir.join("vault.rkpv"),
        KdfParams::minimum(),
        Box::<Keys>::default(),
    );
    commands.dispatch(
        "vault.create",
        &json!({ "account_id": "acct_synthetic", "password": PASSWORD }),
    )?;
    Ok(Setup { dir, commands })
}

const HOST: &str = "chromium made-up";

fn open_extension(commands: &VaultCommands, browser: &str) -> JobResult<String> {
    open_extension_for_test(commands, browser)
}

fn ask(commands: &VaultCommands, browser: &str, session: Option<&str>) -> JobResult<Value> {
    popup(commands, browser, session, "vault.extension.ask", json!({}))
}

/// The requests as the window's status shows them.
fn requests(commands: &VaultCommands) -> JobResult<Vec<String>> {
    let status = window(commands, "vault.status")?;
    Ok(status["extension_requests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["request"].as_str().map(str::to_string))
        .collect())
}

fn approve(commands: &VaultCommands, request: &str, password: &str) -> JobResult<Value> {
    commands.dispatch(
        "vault.extension.unlock",
        &json!({ "request": request, "password": password }),
    )
}

#[test]
fn the_window_opens_a_locked_extension_with_the_password_and_not_itself() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    window(c, "vault.lock")?;
    assert!(!keys_held(c));
    let asked = ask(c, "one", None)?;
    let token = asked["session"].as_str().unwrap_or_default();
    assert_eq!(asked["state"], json!("waiting"));
    assert!(!extension_open(c, token));
    assert_eq!(
        ask(c, "one", Some(token))?,
        json!({ "state": "waiting", "code": "000000" })
    );
    let waiting = requests(c)?;
    assert_eq!(waiting.len(), 1);
    let wrong = approve(c, &waiting[0], "not the password");
    assert_eq!(refused(wrong), Some("unlock_failed".to_string()));
    assert!(!keys_held(c));
    approve(c, &waiting[0], PASSWORD)?;
    assert!(extension_open(c, token));
    assert!(!window_open(c));
    assert_eq!(
        ask(c, "one", Some(token))?,
        json!({ "state": "open", "code": "000000" })
    );
    let again = approve(c, &waiting[0], PASSWORD);
    assert_eq!(refused(again), Some("not_found".to_string()));
    Ok(())
}

#[test]
fn a_request_is_for_one_session_and_can_be_refused_or_run_out() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let token = |answer: Value| answer["session"].as_str().unwrap_or_default().to_string();
    let one = token(ask(c, "one", None)?);
    let waiting = requests(c)?;
    // The pop-up cannot answer itself, and another browser cannot use this token.
    let own = popup(
        c,
        "one",
        Some(&one),
        "vault.extension.unlock",
        json!({ "request": waiting[0], "password": PASSWORD }),
    );
    assert_eq!(refused(own), Some("forbidden".to_string()));
    assert!(state(&c.surfaces).is_anothers("two", &one));
    c.dispatch("vault.extension.refuse", &json!({ "request": waiting[0] }))?;
    assert_eq!(
        ask(c, "one", Some(&one))?,
        json!({ "state": "refused", "code": "000000" })
    );
    assert!(requests(c)?.is_empty());
    assert!(!extension_open(c, &one));
    let two = token(ask(c, "two", None)?);
    let waiting = requests(c)?;
    let later = Instant::now() + ASK_LIFE;
    let gone = state(&c.surfaces).pending(&waiting[0], later).map(drop);
    assert_eq!(gone.err().map(|e| e.code), Some("not_found".to_string()));
    assert!(!extension_open(c, &two));
    // A computer that locks takes what was waiting with it.
    ask(c, "three", None)?;
    c.lock_for_sleep()?;
    assert!(requests(c)?.is_empty());
    Ok(())
}

fn extension(
    commands: &VaultCommands,
    method: &str,
    session: Option<&str>,
    mut params: Value,
) -> JobResult<Value> {
    if let (Some(session), Some(map)) = (session, params.as_object_mut()) {
        map.insert("session".into(), json!(session));
    }
    let caller = Caller {
        channel: Channel::Extension,
        conn: 7,
        peer: &NoPeer,
    };
    commands.dispatch_as(&caller, method, &params)
}

fn popup(
    commands: &VaultCommands,
    browser: &str,
    session: Option<&str>,
    method: &str,
    params: Value,
) -> JobResult<Value> {
    popup_from(commands, browser, HOST, session, method, params)
}

fn popup_from(
    commands: &VaultCommands,
    browser: &str,
    host: &str,
    session: Option<&str>,
    method: &str,
    params: Value,
) -> JobResult<Value> {
    let who = Serving {
        browser: Some(browser.to_string()),
        host: Some(host.to_string()),
        code: Some("000000".to_string()),
        session: session.map(digest_of),
    };
    serving(who, || commands.dispatch(method, &params))
}

fn window(commands: &VaultCommands, method: &str) -> JobResult<Value> {
    commands.dispatch(method, &json!({}))
}

fn refused(result: JobResult<Value>) -> Option<String> {
    result.err().map(|e| e.code)
}

fn locked() -> Option<String> {
    Some("locked".to_string())
}

fn window_open(commands: &VaultCommands) -> bool {
    window(commands, "vault.status").is_ok_and(|s| s["unlocked"] == json!(true))
}

fn extension_open(commands: &VaultCommands, session: &str) -> bool {
    extension(commands, "vault.status", Some(session), json!({}))
        .is_ok_and(|s| s["unlocked"] == json!(true))
}

fn keys_held(commands: &VaultCommands) -> bool {
    commands
        .vault
        .lock()
        .is_ok_and(|slot| slot.as_ref().is_some_and(Vault::is_unlocked))
}

fn keep(commands: &VaultCommands, surface: &str, on: bool) -> JobResult<Value> {
    commands.dispatch(
        "vault.keep_unlocked.set",
        &json!({ "surface": surface, "on": on }),
    )
}

fn matches(commands: &VaultCommands, session: Option<&str>) -> JobResult<Value> {
    extension(
        commands,
        "vault.matches",
        session,
        json!({ "url": "https://site.example" }),
    )
}

#[test]
fn a_locked_window_is_refused_while_the_extension_is_open() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let session = open_extension(c, "one")?;
    window(c, "vault.lock")?;
    assert!(keys_held(c));
    assert!(!window_open(c));
    assert!(extension_open(c, &session));
    assert!(matches(c, Some(&session)).is_ok());
    for method in ["vault.list", "vault.collections", "vault.capture.take"] {
        assert_eq!(refused(window(c, method)), locked(), "{method}");
    }
    assert_eq!(refused(keep(c, "window", true)), locked());
    let path = s.dir.join("vault.rkpv");
    let access = VaultAccess {
        path: &path,
        vault: &c.vault,
        surfaces: &c.surfaces,
        invalidated: None,
    };
    assert_eq!(refused(access.with(|_| Ok(Value::Null))), locked());
    Ok(())
}

#[test]
fn a_locked_extension_is_refused_while_the_window_is_open() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    assert!(window(c, "vault.list").is_ok());
    assert_eq!(refused(matches(c, None)), locked());
    assert_eq!(refused(matches(c, Some("made up"))), locked());
    let status = extension(c, "vault.status", None, json!({}))?;
    assert_eq!(status["unlocked"], json!(false));
    assert_eq!(
        refused(popup(c, "one", None, "vault.get", json!({ "id": "x" }))),
        locked()
    );
    Ok(())
}

#[test]
fn opening_the_window_verifies_also_when_the_keys_are_held() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let session = open_extension(c, "one")?;
    window(c, "vault.lock")?;
    let wrong = c.dispatch("vault.unlock", &json!({ "password": "not the password" }));
    assert_eq!(refused(wrong), Some("unlock_failed".to_string()));
    assert!(!window_open(c));
    assert!(extension_open(c, &session));
    c.dispatch("vault.unlock", &json!({ "password": PASSWORD }))?;
    assert!(window_open(c));
    Ok(())
}

#[test]
fn both_locked_drops_the_keys_and_each_lock_is_its_own() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let one = open_extension(c, "one")?;
    let two = open_extension(c, "two")?;
    popup(c, "one", Some(&one), "vault.lock", json!({}))?;
    assert!(!extension_open(c, &one));
    assert!(extension_open(c, &two));
    assert!(window_open(c));
    window(c, "vault.lock")?;
    assert!(keys_held(c));
    popup(c, "two", Some(&two), "vault.lock", json!({}))?;
    assert!(!keys_held(c));
    Ok(())
}

struct Reads;

impl AgentHook for Reads {
    fn call(
        &self,
        _: &Caller<'_>,
        _: &str,
        _: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        vault.with(|_| Ok(json!({})))
    }
}

#[test]
fn an_agent_needs_the_window_open() -> JobResult<()> {
    let mut s = setup()?;
    let path = s.dir.join("other.rkpv");
    s.commands = VaultCommands::new(path, KdfParams::minimum(), Box::<Keys>::default())
        .with_agent(Arc::new(Reads));
    let c = &s.commands;
    c.dispatch(
        "vault.create",
        &json!({ "account_id": "acct_synthetic", "password": PASSWORD }),
    )?;
    let agent = Caller {
        channel: Channel::Agent,
        conn: 9,
        peer: &NoPeer,
    };
    let ask = || c.dispatch_as(&agent, "vault.agent.services", &json!({}));
    assert!(ask().is_ok());
    open_extension(c, "one")?;
    window(c, "vault.lock")?;
    assert_eq!(refused(ask()), locked());
    Ok(())
}

#[test]
fn the_computer_locks_each_surface_unless_it_is_kept() -> JobResult<()> {
    for (keep_window, keep_extension) in [(false, false), (true, false), (false, true)] {
        let s = setup()?;
        let c = &s.commands;
        keep(c, "window", keep_window)?;
        keep(c, "extension", keep_extension)?;
        let session = open_extension(c, "one")?;
        c.lock_for_sleep()?;
        assert_eq!(window_open(c), keep_window);
        assert_eq!(extension_open(c, &session), keep_extension);
        assert_eq!(keys_held(c), keep_window || keep_extension);
        // Sign-out, shutdown and the engine's end spare nothing.
        c.lock_all()?;
        assert!(!keys_held(c));
        assert!(!extension_open(c, &session));
    }
    Ok(())
}

#[test]
fn the_window_locks_after_thirty_minutes_unused() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let start = Instant::now();
    c.tick(start + 29 * MINUTE, IDLE, start)?;
    assert!(window_open(c));
    c.tick(start + 31 * MINUTE, IDLE, start + 2 * MINUTE)?;
    assert!(window_open(c));
    keep(c, "window", true)?;
    c.tick(start + 90 * MINUTE, IDLE, start)?;
    assert!(window_open(c));
    keep(c, "window", false)?;
    c.tick(start + 90 * MINUTE, IDLE, start)?;
    assert!(!window_open(c));
    assert!(!keys_held(c));
    Ok(())
}

#[test]
fn a_browser_that_stopped_asking_loses_its_session_and_the_keys_go() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let session = open_extension(c, "one")?;
    window(c, "vault.lock")?;
    #[cfg(feature = "broker")]
    c.agent_connection_closed(7);
    c.tick(Instant::now() + MINUTE, IDLE, Instant::now())?;
    assert!(extension_open(c, &session));
    c.tick(Instant::now() + 4 * MINUTE, IDLE, Instant::now())?;
    assert!(!extension_open(c, &session));
    assert_eq!(refused(matches(c, Some(&session))), locked());
    assert!(!keys_held(c));
    Ok(())
}

#[test]
fn only_the_same_browser_comes_back_and_only_when_kept() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    open_extension(c, "one")?;
    let status = |browser: &str| popup(c, browser, None, "vault.status", json!({}));
    assert_eq!(status("one")?.get("session"), None);
    keep(c, "extension", true)?;
    c.tick(
        Instant::now() + 60 * MINUTE,
        IDLE,
        Instant::now() + 60 * MINUTE,
    )?;
    let other = status("two")?;
    assert_eq!(other.get("session"), None);
    assert_eq!(other["unlocked"], json!(false));
    // The same paired key, started by another browser family or extension, is not the same.
    let moved = popup_from(c, "one", "firefox made-up", None, "vault.status", json!({}))?;
    assert_eq!(moved.get("session"), None);
    let back = status("one")?;
    let token = back["session"].as_str().unwrap_or_default();
    assert!(extension_open(c, token));
    // Turning it off puts the lease back at once.
    keep(c, "extension", false)?;
    c.tick(Instant::now() + 4 * MINUTE, IDLE, Instant::now())?;
    assert!(!extension_open(c, token));
    Ok(())
}

#[test]
fn an_extension_changes_only_its_own_setting() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let session = open_extension(c, "one")?;
    let set = popup(
        c,
        "one",
        Some(&session),
        "vault.keep_unlocked.set",
        json!({ "surface": "window", "on": true }),
    )?;
    assert_eq!(set, json!({ "extension": true }));
    assert_eq!(
        window(c, "vault.keep_unlocked")?,
        json!({ "window": false, "extension": true })
    );
    let from_host = extension(c, "vault.keep_unlocked", Some(&session), json!({}));
    assert_eq!(refused(from_host), Some("forbidden".to_string()));
    Ok(())
}

#[test]
fn a_window_that_locks_takes_what_waited_for_its_password() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    ask(c, "one", None)?;
    assert_eq!(requests(c)?.len(), 1);
    window(c, "vault.lock")?;
    assert!(requests(c)?.is_empty());
    ask(c, "one", None)?;
    c.lock_for_sleep()?;
    assert!(requests(c)?.is_empty());
    Ok(())
}

#[test]
fn a_locked_window_answers_only_browser_site_and_kind_for_an_open_extension() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let collections = window(c, "vault.collections")?;
    let saved = c.dispatch(
        "vault.save",
        &json!({ "collection": collections["collections"][0]["id"], "kind": "login",
            "title": "Secret title", "username": "secret-user", "origins": ["https://bank.example"],
            "secrets": { "password": "made-up", "totp_seed": "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ" } }),
    )?;
    let session = open_extension(c, "one")?;
    window(c, "vault.lock")?;
    let page = json!({ "id": saved["id"], "url": "https://bank.example/login" });
    let code = || extension(c, "vault.totp", Some(&session), page.clone());
    assert_eq!(refused(code()), Some("approval_pending".to_string()));
    let status = window(c, "vault.status")?;
    let shown = status["extension_approvals"][0].clone();
    let mut names: Vec<&String> = shown
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["browser", "code", "expires_in", "kind", "request", "site"]
    );
    assert_eq!(shown["browser"], json!("chromium"));
    assert_eq!(shown["kind"], json!("code"));
    let told = shown.to_string();
    assert!(!told.contains("Secret title") && !told.contains("secret-user"));
    assert_eq!(refused(window(c, "vault.owner.pending")), locked());
    c.dispatch(
        "vault.extension.decide",
        &json!({ "request": shown["request"], "approve": true }),
    )?;
    assert!(code().is_ok());
    // A session that has ended can no longer be answered.
    assert_eq!(refused(code()), Some("approval_pending".to_string()));
    let waiting = window(c, "vault.status")?["extension_approvals"][0]["request"].clone();
    open_extension(c, "two")?;
    popup(c, "one", Some(&session), "vault.lock", json!({}))?;
    let late = c.dispatch(
        "vault.extension.decide",
        &json!({ "request": waiting, "approve": true }),
    );
    assert_eq!(refused(late), Some("not_found".to_string()));
    assert_eq!(window(c, "vault.status")?["extension_approvals"], json!([]));
    Ok(())
}

#[test]
fn the_engines_own_work_needs_any_surface_and_callers_do_not_get_it() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    let session = open_extension(c, "one")?;
    window(c, "vault.lock")?;
    let path = s.dir.join("vault.rkpv");
    let access = || VaultAccess {
        path: &path,
        vault: &c.vault,
        surfaces: &c.surfaces,
        invalidated: None,
    };
    let read = || access().with(|v| Ok(json!(v.is_unlocked())));
    assert_eq!(own(EngineUse::Sync, &read)?, json!(true));
    assert_eq!(refused(read()), locked());
    popup(c, "one", Some(&session), "vault.lock", json!({}))?;
    assert_eq!(own(EngineUse::Sync, &read)?, json!(false));
    Ok(())
}

#[test]
fn a_window_that_locks_before_it_is_served_is_refused() -> JobResult<()> {
    let s = setup()?;
    let c = &s.commands;
    open_extension(c, "one")?;
    let path = s.dir.join("vault.rkpv");
    let access = VaultAccess {
        path: &path,
        vault: &c.vault,
        surfaces: &c.surfaces,
        invalidated: None,
    };
    let read = || access.with(|_| Ok(json!(true)));
    // The window was judged; it locks; then the engine's thread serves it.
    assert!(window_open(c));
    window(c, "vault.lock")?;
    own(EngineUse::Sync, || {
        assert_eq!(refused(disown(read)), locked());
        assert!(read().is_ok());
    });
    let status = window(c, "vault.status")?;
    assert_eq!(status["extension_open"], json!(true));
    Ok(())
}
