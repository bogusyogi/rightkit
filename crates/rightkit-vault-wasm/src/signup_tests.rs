//! The state machine against a stand-in for contract C1, which lane L2 owns. The account client, the consent request and
//! the redirect sealing are the real ones; the keys and the service's answers are made up.

use super::*;
use super::{sign_up_pending, sign_up_takes_over};
use serde_json::json;

#[derive(Default)]
struct Keys {
    open: bool,
    account: String,
}

impl KeyCeremony for Keys {
    fn check_strength(&self, master: &str) -> Result<()> {
        if master.chars().count() >= 12 {
            Ok(())
        } else {
            Err(CoreError::invalid("too weak"))
        }
    }
    fn create_vault(&mut self, account_id: &str, _master: &str) -> Result<CreatedVault> {
        self.open = true;
        self.account = account_id.to_string();
        Ok(CreatedVault {
            public_key: "07".repeat(32),
            salt: "00".repeat(16),
            kdf: json!({"memory_kib": 65536}),
            owner_claim: json!({"entry": {}}),
            recovery_code: Zeroizing::new("RPR1-MADE-UP".into()),
        })
    }
    fn discard_vault(&mut self) {
        self.open = false;
    }
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        Ok(plain.iter().map(|b| b ^ 0x55).collect())
    }
    fn open(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if !self.open {
            return Err(CoreError::locked());
        }
        Ok(Zeroizing::new(sealed.iter().map(|b| b ^ 0x55).collect()))
    }
}

/// The value at a JSON pointer; `null` when there is none.
fn at<'v>(value: &'v serde_json::Value, pointer: &str) -> &'v serde_json::Value {
    static NONE: serde_json::Value = serde_json::Value::Null;
    value.pointer(pointer).unwrap_or(&NONE)
}

const ACCOUNT_PW: &str = "account password one";
const MASTER: &str = "a different master password";
const LOGIN: &str = r#"{"account_id":"acct_1","access_ticket":"ticket-made-up","ticket_expires_at":1000,"level1_session":"session-made-up","session_expires_at":1000}"#;

fn config() -> SignUpConfig {
    SignUpConfig {
        cloudflare_client_id: "client-made-up".into(),
        redirect_uri: "https://ward.orthiclabs.com/start".into(),
        worker_bundle_hashes: json!({"index.js": "00"}),
    }
}

fn master(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

fn at_sheet() -> Result<(SignUp, Keys)> {
    let mut s = SignUp::new(config());
    let mut keys = Keys::default();
    s.account("Ward-Dev@Example.com", ACCOUNT_PW)?;
    assert!(matches!(
        s.master_password(master(MASTER), &keys)?,
        Effect::SignUp(_)
    ));
    s.signup_answer(200, r#"{"account_id":"acct_1"}"#, &mut keys)?;
    assert_eq!(s.view().stage, Stage::RecoverySheet);
    Ok((s, keys))
}

fn param<'a>(url: &'a str, name: &str) -> &'a str {
    url.split(['?', '&'])
        .filter_map(|p| p.split_once('='))
        .find(|(n, _)| *n == name)
        .map_or("", |(_, v)| v)
}

/// Sheet saved, signed in, and gone to Cloudflare: `(state, tab_key, sealed)`.
fn away(s: &mut SignUp) -> Result<(String, String, String)> {
    s.sheet_saved()?;
    let Effect::SignIn(_) = s.connect()? else {
        return Err(CoreError::internal());
    };
    match s.sign_in_answer(200, LOGIN)? {
        Effect::Redirect {
            url,
            tab_key,
            sealed,
        } => Ok((
            param(&url, "state").to_string(),
            tab_key.to_string(),
            sealed,
        )),
        _ => Err(CoreError::internal()),
    }
}

#[test]
fn the_master_password_may_not_be_the_account_password_and_nothing_is_sent() -> Result<()> {
    let mut s = SignUp::new(config());
    s.account("ward-dev@example.com", ACCOUNT_PW)?;
    assert!(matches!(
        s.master_password(master(ACCOUNT_PW), &Keys::default())?,
        Effect::None
    ));
    assert_eq!(s.view().stage, Stage::MasterPassword);
    assert!(s.view().error.is_some_and(|e| e.contains("different")));
    assert_eq!(s.checkpoint()?, None);
    Ok(())
}

#[test]
fn a_refused_account_leaves_no_vault() -> Result<()> {
    let mut s = SignUp::new(config());
    let mut keys = Keys::default();
    s.account("ward-dev@example.com", ACCOUNT_PW)?;
    s.master_password(master(MASTER), &keys)?;
    s.signup_answer(409, r#"{"error":{"code":"account_exists"}}"#, &mut keys)?;
    assert_eq!(s.view().stage, Stage::Account);
    assert!(!keys.open);
    Ok(())
}

#[test]
fn a_weak_master_password_makes_no_account() -> Result<()> {
    let mut s = SignUp::new(config());
    s.account("ward-dev@example.com", ACCOUNT_PW)?;
    assert!(matches!(
        s.master_password(master("short"), &Keys::default())?,
        Effect::None
    ));
    assert_eq!(s.view().stage, Stage::MasterPassword);
    Ok(())
}

#[test]
fn the_sheet_survives_a_reload_and_holds_no_secret_in_the_clear() -> Result<()> {
    let (s, mut keys) = at_sheet()?;
    assert_eq!(
        keys.account, "acct_1",
        "keys are derived with the level-1 account id"
    );
    let stored = s.checkpoint()?.ok_or_else(CoreError::internal)?;
    for secret in ["RPR1", ACCOUNT_PW, MASTER] {
        assert!(!stored.contains(secret), "{secret}");
    }
    let s = SignUp::resume(config(), &stored)?;
    assert_eq!(s.view().stage, Stage::RecoverySheet);
    keys.open = false;
    assert!(s.recovery_code(&keys).is_err(), "needs the unlocked vault");
    keys.open = true;
    assert_eq!(*s.recovery_code(&keys)?, "RPR1-MADE-UP");
    Ok(())
}

#[test]
fn connect_leaves_in_this_tab_and_comes_back_to_provision() -> Result<()> {
    let (mut s, keys) = at_sheet()?;
    let (state, tab_key, sealed) = away(&mut s)?;
    // A5 (P1.4): the recovery sheet survives sheet_saved() through Connect / Provisioning / reload
    // until setup finishes (first_sync_done / later / leave).
    assert_eq!(*s.recovery_code(&keys)?, "RPR1-MADE-UP");
    let stored = s.checkpoint()?.ok_or_else(CoreError::internal)?;
    assert!(!stored.contains("session-made-up"));
    assert!(!sealed.contains("session-made-up"));

    // The page reloads: a fresh machine from what was stored still holds the sealed recovery sheet.
    let mut s = SignUp::resume(config(), &stored)?;
    assert_eq!(*s.recovery_code(&keys)?, "RPR1-MADE-UP");
    let query = format!("?code=cf-code&state={state}");
    let Effect::Provision(request) = s.returned(&query, &tab_key, &sealed, 200)? else {
        return Err(CoreError::internal());
    };
    let body: Value = serde_json::from_str(&request.body).map_err(|_| CoreError::internal())?;
    assert_eq!(*at(&body, "/oauth_code"), "cf-code");
    assert_eq!(*at(&body, "/level1_session"), "session-made-up");
    assert_eq!(*at(&body, "/public_key"), "07".repeat(32));
    assert!(!request.body.contains(MASTER));

    s.provision_answer(
        200,
        r#"{"sync_worker_url":"https://w.example.workers.dev"}"#,
    )?;
    assert_eq!(s.view().stage, Stage::FirstSync);
    assert_eq!(
        s.sync_origin().map(|o| o.as_str().to_string()).as_deref(),
        Some("https://w.example.workers.dev")
    );
    s.first_sync_done()?;
    assert_eq!(s.view().stage, Stage::Done);
    assert!(
        s.recovery_code(&keys).is_err(),
        "dropped once setup completes"
    );
    Ok(())
}

#[test]
fn a_bad_return_or_a_failed_setup_can_be_retried_or_skipped() -> Result<()> {
    let (mut s, keys) = at_sheet()?;
    let (_, tab_key, sealed) = away(&mut s)?;
    s.returned("?code=x&state=forged", &tab_key, &sealed, 200)?;
    assert_eq!(s.view().stage, Stage::ProvisionFailed);
    // A5 (P1.4): after a failed Cloudflare setup and reload, the recovery sheet is still recoverable.
    let stored = s.checkpoint()?.ok_or_else(CoreError::internal)?;
    let reloaded = SignUp::resume(config(), &stored)?;
    assert_eq!(*reloaded.recovery_code(&keys)?, "RPR1-MADE-UP");

    // The password was dropped on departure, so a retry asks for it again: a spent ticket is never resent.
    assert!(matches!(s.connect()?, Effect::None));
    assert_eq!(s.view().stage, Stage::SignInAgain);
    let Effect::SignIn(_) = s.sign_in_again(ACCOUNT_PW, "")? else {
        return Err(CoreError::internal());
    };
    assert!(matches!(
        s.sign_in_answer(200, &LOGIN.replace("1000", "3000"))?,
        Effect::Redirect { .. }
    ));
    s.returned("?error=access_denied", "junk", "junk", 2000)?;
    s.later()?;
    assert_eq!((s.view().stage, s.view().local_only), (Stage::Done, true));
    assert!(
        s.recovery_code(&keys).is_err(),
        "dropped when skipping setup"
    );
    Ok(())
}

#[test]
fn an_expired_ticket_is_not_sent() -> Result<()> {
    let (mut s, _keys) = at_sheet()?;
    let (state, tab_key, sealed) = away(&mut s)?;
    let query = format!("?code=cf-code&state={state}");
    assert!(matches!(
        s.returned(&query, &tab_key, &sealed, 1000)?,
        Effect::ForgetRedirect
    ));
    assert_eq!(s.view().stage, Stage::ProvisionFailed);
    Ok(())
}

#[test]
fn sign_up_takes_the_screen_only_on_return_or_while_unfinished() -> Result<()> {
    let (mut s, _keys) = at_sheet()?;
    let pending = s.checkpoint()?;
    let pending = pending.as_deref();
    assert!(sign_up_pending(pending));
    assert!(sign_up_takes_over(pending, false, "", true));
    assert!(!sign_up_takes_over(pending, false, "", false));
    assert!(sign_up_takes_over(pending, true, "?code=x", false));
    s.sheet_saved()?;
    s.later()?;
    s.leave()?;
    let left = s.checkpoint()?;
    assert!(!sign_up_pending(left.as_deref()));
    assert!(!sign_up_takes_over(left.as_deref(), false, "", true));
    // A device-only vault can turn sync on later.
    s.turn_on_sync()?;
    assert_eq!(s.view().stage, Stage::Connect);
    assert!(sign_up_pending(s.checkpoint()?.as_deref()));
    assert!(!sign_up_pending(None));
    Ok(())
}
