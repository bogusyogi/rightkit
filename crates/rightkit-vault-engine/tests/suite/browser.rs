//! The browser path with nothing standing in: a signed request goes through the real native host, the real pairing
//! check and a real vault. Only the places keys are kept are in memory.
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64ct::{Base64, Encoding};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, DeviceKeyStore, JobError, JobResult, Sink, VaultAccess,
    VaultCommands,
};
use rightkit_password_vault::KdfParams;
use rightkit_password_vault::SecretString;
use rightkit_vault_agent::{FillRequest, FillSink};
use rightkit_vault_engine::fill_queue::BrowserFillQueue;
use rightkit_vault_engine::pairing::{BrowserPairing, PairingStore};
use rightkit_vault_engine::popup::PopupVault;
use rightkit_vault_engine::{hook, WindowModule};
use rightkit_vault_native_host::identity::{Browser, Caller as HostCaller};
use rightkit_vault_native_host::protocol::Host;
use rightkit_vault_native_host::upstream::{Gate, Upstream, UpstreamError, AUTHORIZE, PAIR};
use serde_json::{json, Value};
use zeroize::Zeroizing;

#[derive(Default, Clone)]
struct Memory(Arc<Mutex<Option<Vec<u8>>>>);

impl PairingStore for Memory {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().map_err(|e| e.to_string())?.clone())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        *self.0.lock().map_err(|e| e.to_string())? = Some(bytes.to_vec());
        Ok(())
    }
}

impl DeviceKeyStore for Memory {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(PairingStore::load(self)?.map(Zeroizing::new))
    }

    fn save(&self, key: &[u8]) -> Result<(), String> {
        PairingStore::save(self, key)
    }

    fn save_keep_unlocked(&self, _value: u8) -> Result<(), String> {
        Ok(())
    }
}

struct NoAgent;

impl AgentHook for NoAgent {
    fn call(&self, _: &Caller<'_>, _: &str, _: &Value, _: &VaultAccess<'_>) -> JobResult<Value> {
        Err(JobError::new("unknown_method", "no agent"))
    }
}

/// The real vault's commands, noting which were asked: each of those would count as the owner being there.
struct Noting {
    inner: Arc<VaultCommands>,
    asked: Mutex<Vec<String>>,
}

impl CommandSet for Noting {
    fn methods(&self) -> Vec<String> {
        self.inner.methods()
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push(method.to_string());
        }
        self.inner.call(method, params, dry_run, emit)
    }
}

struct Engine {
    pairing: Arc<BrowserPairing>,
    commands: Arc<Noting>,
}

fn code_of(error: &JobError) -> UpstreamError {
    // The native host's own list: a code it does not pass on must fail here as it would in a browser.
    UpstreamError::of(error.code.as_ref())
}

impl Gate for Engine {
    fn ask_gate(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        let now = Instant::now();
        match method {
            PAIR => self.pairing.pair(&params, now),
            AUTHORIZE => self.pairing.authorize(&params, now),
            _ => Err(JobError::new("unknown_method", "unknown")),
        }
        .map_err(|e| code_of(&e))
    }
}

impl Upstream for Engine {
    fn call(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        let sink: Sink = Arc::new(|_| {});
        self.commands
            .inner
            .call(method, &params, false, &sink)
            .map_err(|e| code_of(&e))
    }
}

struct Extension {
    key: SigningKey,
    counter: Cell<u64>,
    /// What the extension keeps once the app has opened it; it goes with every request.
    session: RefCell<Option<String>>,
}

impl Extension {
    fn new(byte: u8) -> Option<Extension> {
        Some(Extension {
            key: SigningKey::from_slice(&[byte; 32]).ok()?,
            counter: Cell::new(0),
            session: RefCell::new(None),
        })
    }

    fn public(&self) -> String {
        Base64::encode_string(self.key.verifying_key().to_sec1_point(false).as_bytes())
    }
}

struct Behind {
    clipboard: Arc<Mutex<Vec<String>>>,
    agent: Arc<AtomicBool>,
    fill_queue: Arc<BrowserFillQueue>,
    host: Host<Engine2>,
    commands: Arc<Noting>,
    pairing: Arc<BrowserPairing>,
    dir: PathBuf,
}

/// The host owns its engine, so it gets a handle of its own to the same one.
struct Engine2(Arc<Engine>);

impl Upstream for Engine2 {
    fn call(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        self.0.call(method, params)
    }
}

impl Gate for Engine2 {
    fn ask_gate(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        self.0.ask_gate(method, params)
    }
}

impl Drop for Behind {
    fn drop(&mut self) {
        let _removed = std::fs::remove_dir_all(&self.dir).is_ok();
    }
}

fn window(commands: &Noting, method: &str, params: Value) -> Value {
    let sink: Sink = Arc::new(|_| {});
    let answer = commands.inner.call(method, &params, false, &sink);
    assert!(
        answer.is_ok(),
        "{method}: {:?}",
        answer.err().map(|e| e.message)
    );
    answer.unwrap_or_default()
}

/// A created, unlocked vault with one login for `https://shop.example`, behind the host.
fn browser(name: &str) -> (Behind, String) {
    let dir = std::env::temp_dir().join(format!("rk-browser-{name}-{}", std::process::id()));
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
    assert!(std::fs::create_dir_all(&dir).is_ok());
    let pairing = BrowserPairing::new(Box::new(Memory::default()));
    let vault = VaultCommands::new(
        dir.join("vault"),
        KdfParams::minimum(),
        Box::new(Memory::default()),
    )
    .with_agent(hook(pairing.clone(), Arc::new(NoAgent)));
    let commands = Arc::new(Noting {
        inner: Arc::new(vault),
        asked: Mutex::new(Vec::new()),
    });
    let agent = Arc::new(AtomicBool::new(false));
    let working = agent.clone();
    let clipboard = Arc::new(Mutex::new(Vec::<String>::new()));
    let copied = clipboard.clone();
    let fill_queue = Arc::new(BrowserFillQueue::new());
    pairing.serve_popup(PopupVault {
        recent: Box::new(Memory::default()),
        copy: Arc::new(move |value| {
            copied
                .lock()
                .map_err(|e| e.to_string())?
                .push(value.to_string());
            Ok(())
        }),
        commands: commands.clone(),
        never: Box::new(Memory::default()),
        agent_at_work: Arc::new(move || working.load(Ordering::SeqCst)),
        fill_queue: Some(Arc::clone(&fill_queue)),
    });
    window(
        &commands,
        "vault.create",
        json!({ "account_id": "made-up-account", "password": "made-up test passphrase 41" }),
    );
    let collections = window(&commands, "vault.collections", json!({}));
    let saved = window(
        &commands,
        "vault.save",
        json!({ "collection": collections["collections"][0]["id"], "kind": "login", "title": "Shop",
            "username": "u", "origins": ["https://shop.example"],
            "secrets": { "password": "old-made-up", "totp_seed": "JBSWY3DPEHPK3PXP" } }),
    );
    let engine = Arc::new(Engine {
        pairing: pairing.clone(),
        commands: commands.clone(),
    });
    let caller = HostCaller {
        browser: Browser::Chromium,
        extension_id: "synthetic".to_string(),
    };
    let host = Host::new("com.example.vault", Engine2(engine.clone()), caller)
        .with_gate(Box::new(Engine2(engine)));
    let id = saved["id"].as_str().unwrap_or_default().to_string();
    (
        Behind {
            clipboard,
            agent,
            fill_queue,
            host,
            commands,
            pairing,
            dir,
        },
        id,
    )
}

impl Behind {
    fn send(&self, method: &str, params: Value) -> Value {
        let request = json!({ "v": 1, "id": "1", "method": method, "params": params });
        let reply = self.host.handle(request.to_string().as_bytes());
        serde_json::from_slice(&reply).unwrap_or_default()
    }

    /// The extension asks, and the person types the master password into the app's window.
    fn open(&self, extension: &Extension) {
        let asked = self.signed(extension, "popup.unlock_in_app", json!({}));
        assert_eq!(asked["result"]["state"], "waiting", "{asked}");
        *extension.session.borrow_mut() = asked["result"]["session"].as_str().map(str::to_string);
        let status = window(&self.commands, "vault.status", json!({}));
        window(
            &self.commands,
            "vault.extension.unlock",
            json!({ "request": status["extension_requests"][0]["request"],
                "password": "made-up test passphrase 41" }),
        );
    }

    fn signed(&self, extension: &Extension, method: &str, mut params: Value) -> Value {
        if let (Some(session), Some(map)) = (&*extension.session.borrow(), params.as_object_mut()) {
            map.insert("session".into(), json!(session));
        }
        extension.counter.set(extension.counter.get() + 1);
        let body =
            json!({ "method": method, "params": params, "counter": extension.counter.get() })
                .to_string();
        let signature: Signature = extension.key.sign(body.as_bytes());
        self.send(
            "signed",
            json!({ "key": extension.public(), "body": body,
                "signature": Base64::encode_string(&signature.to_bytes()) }),
        )
    }

    fn click(&self, extension: &Extension, origin: &str, item: &str) -> Value {
        let mut params = json!({ "origin": origin, "item_id": item });
        if origin != "popup" {
            params["document_id"] = json!("doc-1");
            params["frame_id"] = json!(0);
        }
        self.signed(extension, "gesture", params)["result"]["token"].clone()
    }

    fn pair(&self, extension: &Extension) {
        let asked = self.send("pair", json!({ "key": extension.public() }));
        assert_eq!(asked["result"]["state"], "pending");
        let decided = self.pairing.call(
            "vault.browser.pair_decide",
            &json!({ "key": extension.public(), "approve": true }),
        );
        assert!(decided.is_ok());
    }
}

const PAGE: &str = "https://shop.example";

fn page(extra: Value) -> Value {
    let mut page = json!({ "origin": PAGE, "top_origin": PAGE, "frame_id": 0 });
    if let (Some(page), Some(extra)) = (page.as_object_mut(), extra.as_object()) {
        page.extend(extra.clone());
    }
    page
}

#[test]
fn a_password_leaves_only_for_a_paired_browser_after_its_click() {
    let (browser, id) = browser("fill");
    let extension = Extension::new(7);
    assert!(extension.is_some());
    let Some(extension) = extension else { return };
    let fill = page(json!({ "item_id": id }));

    // S1: a program that started the host asks outright, then signs with a key nobody approved.
    let bare = browser.send("fill", fill.clone());
    assert_eq!(bare["error"]["code"], "signature_required");
    let stranger = browser.signed(&extension, "fill", fill.clone());
    assert_eq!(stranger["error"]["code"], "unpaired");

    browser.pair(&extension);
    browser.open(&extension);
    let unclicked = browser.signed(&extension, "fill", fill.clone());
    assert_eq!(unclicked["error"]["code"], "no_gesture");
    let token = browser.click(&extension, PAGE, &id);
    let filled = browser.signed(
        &extension,
        "fill",
        page(json!({ "item_id": id, "token": token, "document_id": "doc-1" })),
    );
    assert_eq!(filled["result"]["password"], "old-made-up", "{filled}");
}

#[test]
fn the_popup_searches_shows_reveals_codes_saves_and_generates_on_the_real_vault() {
    let (browser, id) = browser("popup");
    let extension = Extension::new(8);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);

    let found = browser.signed(&extension, "popup.search", json!({ "text": "shop" }));
    assert_eq!(found["result"]["items"][0]["id"], id.as_str(), "{found}");
    let item = browser.signed(&extension, "popup.item", json!({ "id": id }));
    assert_eq!(item["result"]["codes"]["totp"], true, "{item}");

    let token = browser.click(&extension, "popup", &id);
    let shown = browser.signed(
        &extension,
        "popup.reveal",
        json!({ "id": id, "field": "password", "token": token }),
    );
    assert_eq!(shown["result"]["value"], "old-made-up", "{shown}");
    let token = browser.click(&extension, "popup", &id);
    let code = browser.signed(
        &extension,
        "popup.totp",
        json!({ "id": id, "token": token }),
    );
    assert_eq!(
        code["result"]["code"].as_str().map(str::len),
        Some(6),
        "{code}"
    );

    let token = browser.click(&extension, "popup", &id);
    let saved = browser.signed(
        &extension,
        "popup.save",
        json!({ "id": id, "expected_revision": item["result"]["revision"], "title": "Shop two",
            "token": token }),
    );
    assert_eq!(saved["result"]["title"], "Shop two", "{saved}");
    let made = browser.signed(&extension, "popup.generate", json!({}));
    assert!(made["result"]["value"].is_string(), "{made}");
}

#[test]
fn a_sign_in_is_offered_and_kept_on_the_real_vault_and_an_offer_is_not_the_owner_being_there() {
    let (browser, id) = browser("offer");
    let extension = Extension::new(9);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);
    let login = |username: &str, password: &str| json!({ "origin": PAGE, "username": username, "password": password });
    let offer = |username: &str, password: &str| {
        browser.signed(&extension, "popup.offer", login(username, password))["result"]["kind"]
            .clone()
    };

    if let Ok(mut asked) = browser.commands.asked.lock() {
        asked.clear();
    }
    assert_eq!(offer("u", "old-made-up"), "none");
    assert_eq!(offer("u", "new-made-up"), "update");
    assert_eq!(offer("other", "x-made-up"), "new");
    // A page can cause an offer on its own, so it must not put off the idle lock.
    let asked = browser
        .commands
        .asked
        .lock()
        .map(|a| a.clone())
        .unwrap_or_default();
    assert!(asked.is_empty(), "{asked:?}");

    for (username, password, kind) in [
        ("u", "new-made-up", "update"),
        ("other", "x-made-up", "new"),
    ] {
        let token = browser.click(&extension, "popup", PAGE);
        let mut params = login(username, password);
        params["token"] = token;
        let kept = browser.signed(&extension, "popup.keep", params);
        assert_eq!(kept["result"]["kind"], kind, "{kept}");
    }
    assert_eq!(offer("u", "new-made-up"), "none");
    assert_eq!(offer("other", "x-made-up"), "none");
    let never = browser.signed(&extension, "popup.never", json!({ "origin": PAGE }));
    assert_eq!(never["ok"], true, "{never}");
    assert_eq!(offer("u", "newer-made-up"), "none");

    // The window lists the refused site and takes it back; the browser cannot.
    let listed = || {
        browser
            .pairing
            .call("vault.browser.never_list", &json!({}))
            .ok()
    };
    assert_eq!(listed(), Some(json!({ "origins": [PAGE] })));
    for method in ["vault.browser.never_list", "vault.browser.never_remove"] {
        let asked = browser.signed(&extension, method, json!({ "origin": PAGE }));
        assert_eq!(asked.get("ok"), Some(&json!(false)), "{asked}");
    }
    assert_eq!(listed(), Some(json!({ "origins": [PAGE] })));
    let removed = browser
        .pairing
        .call("vault.browser.never_remove", &json!({ "origin": PAGE }));
    assert_eq!(removed.ok(), Some(json!({})));
    assert_eq!(listed(), Some(json!({ "origins": [] })));
    assert_eq!(offer("u", "newer-made-up"), "update");
    let revealed = window(
        &browser.commands,
        "vault.reveal",
        json!({ "id": id, "field": "password" }),
    );
    assert_eq!(revealed["value"], "new-made-up");
}

#[test]
fn a_sign_in_that_could_mean_several_logins_changes_only_the_one_picked_from_the_offer() {
    let (browser, id) = browser("choose");
    let extension = Extension::new(11);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);
    let login = |username: &str, password: &str| json!({ "origin": PAGE, "username": username, "password": password });
    let offer = |username: &str, password: &str| {
        browser
            .signed(&extension, "popup.offer", login(username, password))
            .get("result")
            .cloned()
            .unwrap_or_default()
    };
    let keep = |username: &str, password: &str, choice: Option<(&Value, &str)>| {
        let mut params = login(username, password);
        if let Some(map) = params.as_object_mut() {
            map.insert("token".into(), browser.click(&extension, "popup", PAGE));
            if let Some((number, id)) = choice {
                map.insert("offer".into(), number.clone());
                map.insert("id".into(), json!(id));
            }
        }
        browser.signed(&extension, "popup.keep", params)
    };
    let password = |id: &str| {
        window(
            &browser.commands,
            "vault.reveal",
            json!({ "id": id, "field": "password" }),
        )
        .get("value")
        .cloned()
    };
    let kind = |answer: &Value| answer.pointer("/result/kind").cloned();
    let code = |answer: &Value| answer.pointer("/error/code").cloned();

    // No user name: even the only login of the site is not picked without the person.
    let asked = offer("", "no-name-made-up");
    assert_eq!(asked.get("kind"), Some(&json!("new")), "{asked}");
    let first = asked.pointer("/candidates/0/id");
    assert_eq!(first, Some(&json!(id)), "{asked}");
    assert!(!asked.to_string().contains("made-up"), "{asked}");
    let number = asked.get("offer").cloned().unwrap_or_default();

    // An id the offer did not name, another user name and no offer number are refused.
    for (username, number, chosen) in [
        ("", number.clone(), "another"),
        ("u", number.clone(), id.as_str()),
        ("", Value::Null, id.as_str()),
    ] {
        let refused = keep(username, "no-name-made-up", Some((&number, chosen)));
        assert_eq!(code(&refused), Some(json!("not_offered")), "{refused}");
    }
    assert_eq!(password(&id), Some(json!("old-made-up")));
    let kept = keep("", "no-name-made-up", Some((&number, &id)));
    assert_eq!(kind(&kept), Some(json!("update")), "{kept}");
    assert_eq!(password(&id), Some(json!("no-name-made-up")));
    let again = offer("", "no-name-made-up");
    assert_eq!(again.get("kind"), Some(&json!("none")), "{again}");

    // Without a choice a new login is saved and the old one stays.
    let updated = keep("u", "first-made-up", None);
    assert_eq!(kind(&updated), Some(json!("update")), "{updated}");
    let asked = offer("", "second-made-up");
    let number = asked.get("offer").cloned().unwrap_or_default();
    let saved = keep("", "second-made-up", None);
    assert_eq!(kind(&saved), Some(json!("new")), "{saved}");
    assert_eq!(password(&id), Some(json!("first-made-up")));

    // A login that changed after the offer is left alone.
    let updated = keep("u", "third-made-up", None);
    assert_eq!(kind(&updated), Some(json!("update")), "{updated}");
    let stale = keep("", "fourth-made-up", Some((&number, &id)));
    assert_eq!(code(&stale), Some(json!("conflict")), "{stale}");
    assert_eq!(password(&id), Some(json!("third-made-up")));
}

#[test]
fn an_offer_is_one_browsers_new_only_creates_and_a_lock_drops_offers() {
    let (browser, id) = browser("offers");
    let (Some(extension), Some(other)) = (Extension::new(12), Extension::new(13)) else {
        return;
    };
    for one in [&extension, &other] {
        browser.pair(one);
        browser.open(one);
    }
    let call = |who: &Extension, method: &str, password: &str, more: Value| {
        let mut params = json!({ "origin": PAGE, "username": "", "password": password });
        if let (Some(map), Some(more)) = (params.as_object_mut(), more.as_object()) {
            map.extend(more.clone());
            if method == "popup.keep" {
                map.insert("token".into(), browser.click(who, "popup", PAGE));
            }
        }
        browser.signed(who, method, params)
    };
    let number = |answer: &Value| answer.pointer("/result/offer").cloned();
    let code = |answer: &Value| answer.pointer("/error/code").cloned();
    let kind = |answer: &Value| answer.pointer("/result/kind").cloned();
    let logins = || {
        window(&browser.commands, "vault.list", json!({}))
            .get("items")
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    };
    let password = || {
        window(
            &browser.commands,
            "vault.reveal",
            json!({ "id": id, "field": "password" }),
        )
        .get("value")
        .cloned()
    };

    let asked = call(&extension, "popup.offer", "one-made-up", json!({}));
    let pick = json!({ "offer": number(&asked), "id": id });
    let stolen = call(&other, "popup.keep", "one-made-up", pick.clone());
    assert_eq!(code(&stolen), Some(json!("not_offered")), "{stolen}");

    // "Save new" beside a login of the same user name creates and changes nothing, also when asked twice.
    let new = json!({ "new": true, "username": "u" });
    let before = logins();
    let made = call(&extension, "popup.keep", "two-made-up", new.clone());
    assert_eq!(kind(&made), Some(json!("new")), "{made}");
    let again = call(&extension, "popup.keep", "two-made-up", new);
    assert_eq!(kind(&again), Some(json!("none")), "{again}");
    assert_eq!(logins(), before + 1);
    assert_eq!(password(), Some(json!("old-made-up")));

    // Of several candidates only the picked one changes, and asking again after it is no error.
    let asked = call(&extension, "popup.offer", "three-made-up", json!({}));
    assert!(asked.pointer("/result/candidates/1").is_some(), "{asked}");
    let pick = json!({ "offer": number(&asked), "id": id });
    let kept = call(&extension, "popup.keep", "three-made-up", pick.clone());
    assert_eq!(kind(&kept), Some(json!("update")), "{kept}");
    let again = call(&extension, "popup.keep", "three-made-up", pick);
    assert_eq!(kind(&again), Some(json!("none")), "{again}");
    assert_eq!(password(), Some(json!("three-made-up")));
    let others = window(&browser.commands, "vault.list", json!({}))
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for item in others {
        let other_id = item.get("id").cloned().unwrap_or_default();
        if other_id != json!(id) {
            let kept = window(
                &browser.commands,
                "vault.reveal",
                json!({ "id": other_id, "field": "password" }),
            );
            assert_eq!(kept.get("value"), Some(&json!("two-made-up")));
        }
    }

    // A lock of the vault drops every offer.
    let asked = call(&extension, "popup.offer", "four-made-up", json!({}));
    let pick = json!({ "offer": number(&asked), "id": id });
    window(&browser.commands, "vault.lock", json!({}));
    window(
        &browser.commands,
        "vault.unlock",
        json!({ "password": "made-up test passphrase 41" }),
    );
    *extension.session.borrow_mut() = None;
    browser.open(&extension);
    let stale = call(&extension, "popup.keep", "four-made-up", pick);
    assert_eq!(code(&stale), Some(json!("not_offered")), "{stale}");
    assert_eq!(password(), Some(json!("three-made-up")));

    // A site never to be asked about gets no candidates and no write.
    let never = browser.signed(&extension, "popup.never", json!({ "origin": PAGE }));
    assert_eq!(never.get("ok"), Some(&json!(true)), "{never}");
    let asked = call(&extension, "popup.offer", "five-made-up", json!({}));
    assert_eq!(kind(&asked), Some(json!("none")), "{asked}");
    let refused = call(
        &extension,
        "popup.keep",
        "five-made-up",
        json!({ "new": true }),
    );
    assert_eq!(kind(&refused), Some(json!("none")), "{refused}");
}

#[test]
fn an_update_changes_only_the_login_it_showed() {
    let (browser, id) = browser("shown");
    let extension = Extension::new(14);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);
    let login = json!({ "origin": PAGE, "username": "u", "password": "new-made-up" });
    let shown = browser.signed(&extension, "popup.offer", login.clone());
    assert_eq!(
        shown.pointer("/result/kind"),
        Some(&json!("update")),
        "{shown}"
    );
    assert_eq!(shown.pointer("/result/id"), Some(&json!(id)), "{shown}");

    // The shown login goes to the trash and another takes its user name.
    let collection = window(&browser.commands, "vault.collections", json!({}))
        .pointer("/collections/0/id")
        .cloned();
    window(&browser.commands, "vault.trash", json!({ "id": id }));
    let other = window(
        &browser.commands,
        "vault.save",
        json!({ "collection": collection, "kind": "login", "title": "Other", "username": "u",
            "origins": [PAGE], "secrets": { "password": "other-made-up" } }),
    )
    .get("id")
    .cloned();
    let named = json!({ "offer": shown.pointer("/result/offer"), "id": id });
    for more in [json!({}), named] {
        let mut params = login.clone();
        if let (Some(map), Some(more)) = (params.as_object_mut(), more.as_object()) {
            map.extend(more.clone());
            map.insert("token".into(), browser.click(&extension, "popup", PAGE));
        }
        let kept = browser.signed(&extension, "popup.keep", params);
        assert_eq!(
            kept.pointer("/error/code"),
            Some(&json!("conflict")),
            "{kept}"
        );
    }
    let kept = window(
        &browser.commands,
        "vault.reveal",
        json!({ "id": other, "field": "password" }),
    );
    assert_eq!(kept.get("value"), Some(&json!("other-made-up")));
}

#[test]
fn a_popup_lock_and_an_unpair_drop_the_browsers_offers() {
    let (browser, id) = browser("dropped");
    let extension = Extension::new(15);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);
    let login = json!({ "origin": PAGE, "username": "", "password": "new-made-up" });
    let offer = || {
        browser
            .signed(&extension, "popup.offer", login.clone())
            .pointer("/result/offer")
            .cloned()
    };
    let pick = |number: Option<Value>| {
        let mut params = login.clone();
        if let Some(map) = params.as_object_mut() {
            map.insert("offer".into(), number.unwrap_or_default());
            map.insert("id".into(), json!(id));
            map.insert("token".into(), browser.click(&extension, "popup", PAGE));
        }
        browser.signed(&extension, "popup.keep", params)
    };
    let reopen = || {
        *extension.session.borrow_mut() = None;
        browser.open(&extension);
    };

    let number = offer();
    let locked = browser.signed(&extension, "popup.lock", json!({}));
    assert_eq!(locked.get("ok"), Some(&json!(true)), "{locked}");
    reopen();
    let stale = pick(number);
    assert_eq!(
        stale.pointer("/error/code"),
        Some(&json!("not_offered")),
        "{stale}"
    );

    let number = offer();
    let unpaired = browser.pairing.call(
        "vault.browser.unpair",
        &json!({ "key": extension.public() }),
    );
    assert!(unpaired.is_ok());
    browser.pair(&extension);
    reopen();
    let stale = pick(number);
    assert_eq!(
        stale.pointer("/error/code"),
        Some(&json!("not_offered")),
        "{stale}"
    );
}

#[test]
fn the_popup_passes_only_what_it_names_and_nothing_while_an_agent_works() {
    let (browser, id) = browser("rules");
    let extension = Extension::new(10);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);

    let bare = browser.signed(
        &extension,
        "popup.reveal",
        json!({ "id": id, "field": "password" }),
    );
    assert_eq!(bare["error"]["code"], "no_gesture", "{bare}");
    let other = browser.click(&extension, "popup", "another-item");
    let borrowed = browser.signed(
        &extension,
        "popup.reveal",
        json!({ "id": id, "field": "password", "token": other }),
    );
    assert_eq!(borrowed["error"]["code"], "no_gesture", "{borrowed}");
    // A command the window has and the pop-up does not name is checked and dropped.
    let unnamed = browser.signed(&extension, "popup.delete", json!({ "id": id }));
    assert_eq!(unnamed["ok"], false, "{unnamed}");
    let still = browser.signed(&extension, "popup.item", json!({ "id": id }));
    assert_eq!(still["result"]["id"], id.as_str(), "{still}");

    browser.agent.store(true, Ordering::SeqCst);
    let busy = browser.signed(&extension, "popup.item", json!({ "id": id }));
    assert_eq!(busy["ok"], false, "{busy}");
    let locked = browser.signed(&extension, "popup.lock", json!({}));
    assert_eq!(locked["ok"], true, "{locked}");
}

#[test]
fn a_new_login_is_made_copied_by_the_app_and_offered_again_as_recently_used() {
    let (browser, first) = browser("new");
    let extension = Extension::new(11);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);

    let unclicked = browser.signed(&extension, "popup.create", json!({ "title": "New one" }));
    assert_eq!(unclicked["error"]["code"], "no_gesture", "{unclicked}");
    let token = browser.click(&extension, "popup", "new");
    let made = browser.signed(
        &extension,
        "popup.create",
        json!({ "title": "New one", "username": "n", "password": "typed-made-up-7", "token": token }),
    );
    let id = made["result"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(!id.is_empty(), "{made}");

    let token = browser.click(&extension, "popup", &first);
    let copied = browser.signed(
        &extension,
        "popup.copy",
        json!({ "id": first, "field": "password", "token": token }),
    );
    assert_eq!(
        copied["result"],
        json!({ "cleared_after_seconds": 30 }),
        "{copied}"
    );
    assert_eq!(
        browser
            .clipboard
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default(),
        vec!["old-made-up".to_string()]
    );

    let recent = browser.signed(&extension, "popup.recent", json!({}));
    let ids: Vec<&str> = recent["result"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(ids, vec![first.as_str(), id.as_str()], "{recent}");
}

#[test]
fn owner_approved_agent_fill_reaches_paired_extension_while_agent_is_at_work_and_clears_on_lock() {
    let (browser, id) = browser("agent-fill");
    let extension = Extension::new(12);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);

    browser.agent.store(true, Ordering::SeqCst);
    let secret = SecretString::new("agent-fill-secret-1".into());
    assert!(browser
        .fill_queue
        .fill(FillRequest {
            host: "shop.example",
            target: "password",
            item_id: &id,
            secret: &secret,
        })
        .is_ok());

    let wrong = browser.signed(
        &extension,
        "popup.agent_fill",
        json!({ "host": "evil.example", "target": "password" }),
    );
    assert_eq!(wrong["result"]["pending"], false, "{wrong}");

    let taken = browser.signed(
        &extension,
        "popup.agent_fill",
        json!({ "host": "shop.example", "target": "password" }),
    );
    assert_eq!(taken["result"]["pending"], true, "{taken}");
    assert_eq!(taken["result"]["item_id"], id.as_str(), "{taken}");
    assert_eq!(taken["result"]["value"], "agent-fill-secret-1", "{taken}");

    let empty = browser.signed(
        &extension,
        "popup.agent_fill",
        json!({ "host": "shop.example", "target": "password" }),
    );
    assert_eq!(empty["result"]["pending"], false, "{empty}");

    assert!(browser
        .fill_queue
        .fill(FillRequest {
            host: "shop.example",
            target: "password",
            item_id: &id,
            secret: &secret,
        })
        .is_ok());
    let locked = browser.signed(&extension, "popup.lock", json!({}));
    assert_eq!(locked["ok"], true, "{locked}");
    let after_lock = browser.signed(
        &extension,
        "popup.agent_fill",
        json!({ "host": "shop.example", "target": "password" }),
    );
    assert_eq!(after_lock["error"]["code"], "locked", "{after_lock}");
    // Opened again, the fill that was waiting is gone.
    browser.agent.store(false, Ordering::SeqCst);
    browser.open(&extension);
    let reopened = browser.signed(
        &extension,
        "popup.agent_fill",
        json!({ "host": "shop.example", "target": "password" }),
    );
    assert_eq!(reopened["result"]["pending"], false, "{reopened}");
}

#[test]
fn every_popup_command_works_with_only_the_extension_open() {
    let (browser, id) = browser("only-extension");
    let extension = Extension::new(13);
    let Some(extension) = extension else { return };
    browser.pair(&extension);
    browser.open(&extension);
    window(&browser.commands, "vault.lock", json!({}));
    let ok = |method: &str, params: Value| {
        let answer = browser.signed(&extension, method, params);
        assert_eq!(answer["ok"], true, "{method}: {answer}");
        answer["result"].clone()
    };
    let click = |origin: &str, item: &str| browser.click(&extension, origin, item);

    assert_eq!(ok("popup.status", json!({}))["unlocked"], true);
    ok("popup.keep_unlocked", json!({}));
    let token = click("popup", "keep_unlocked");
    ok(
        "popup.keep_unlocked.set",
        json!({ "on": false, "token": token }),
    );
    assert_eq!(ok("popup.unlock_in_app", json!({}))["state"], "open");
    ok("popup.search", json!({ "text": "shop" }));
    let item = ok("popup.item", json!({ "id": id }));
    let token = click("popup", &id);
    ok(
        "popup.reveal",
        json!({ "id": id, "field": "password", "token": token }),
    );
    let token = click("popup", &id);
    ok("popup.totp", json!({ "id": id, "token": token }));
    let token = click("popup", &id);
    ok(
        "popup.save",
        json!({ "id": id, "expected_revision": item["revision"], "title": "Shop two", "token": token }),
    );
    ok("popup.generate", json!({}));
    let login =
        |username: &str| json!({ "origin": PAGE, "username": username, "password": "x-made-up" });
    for username in ["u", "another"] {
        ok("popup.offer", login(username));
        let token = click("popup", PAGE);
        let mut params = login(username);
        params["token"] = token;
        ok("popup.keep", params);
    }
    ok("popup.never", json!({ "origin": PAGE }));
    let token = click("popup", "new");
    ok(
        "popup.create",
        json!({ "title": "New one", "username": "n", "password": "typed-made-up-7", "token": token }),
    );
    let token = click("popup", &id);
    ok(
        "popup.copy",
        json!({ "id": id, "field": "password", "token": token }),
    );
    ok("popup.recent", json!({}));
    ok(
        "popup.agent_fill",
        json!({ "host": "shop.example", "target": "password" }),
    );
    ok("popup.lock", json!({}));
}
