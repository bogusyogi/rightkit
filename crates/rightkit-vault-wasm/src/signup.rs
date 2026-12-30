//! Sign-up as one state machine (P1.3): account, master password, recovery sheet, Cloudflare setup, first sync. The
//! page sends what the person did and draws `SignUp::view`; every order and refusal is here.
//!
//! The keys and the vault format belong to `rightkit-password-vault` (contract C1); this file reaches them only through
//! `KeyCeremony`.
//!
//! What a reload keeps is `SignUp::checkpoint`: the stage, the email, the account id, the vault's address and the sealed
//! recovery sheet. No password, verifier or ticket is in it.
#![deny(unsafe_code)]

use data_encoding::BASE64URL_NOPAD;
use rightkit_cloudflare_setup::{ConnectError, ConsentRequest};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::account::{self, AccountRequest, Provision};
use crate::app::app;
use crate::crypt::{aead_open, aead_seal, random_array, NONCE_LEN};
use crate::error::{Code, CoreError, Result};
use crate::origin::PinnedOrigin;
use crate::session::Core;

/// What contract C1 and the vault format give sign-up. Implemented over `rightkit-password-vault`.
pub trait KeyCeremony {
    /// The C1 strength floor, checked before any key derivation.
    fn check_strength(&self, master: &str) -> Result<()>;
    /// Create the vault of `account_id` and keep it open. The recovery code it returns must open it (R9).
    fn create_vault(&mut self, account_id: &str, master: &str) -> Result<CreatedVault>;
    /// Drop the vault just created: the account that owns it was not made.
    fn discard_vault(&mut self);
    /// Seal bytes under a key of the open vault, so a reload can show them again after unlock.
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>>;
    fn open(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>>;
}

/// The public half of what a new vault gives setup, and its one secret, the recovery code.
pub struct CreatedVault {
    /// The C2 proof key, and the salt and cost its keys were derived with: hex, hex, `{memory_kib, ..}`.
    pub public_key: String,
    pub salt: String,
    pub kdf: Value,
    /// `{entry}`: the root self-enrolment whose `account` is the account id.
    pub owner_claim: Value,
    pub recovery_code: Zeroizing<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Account,
    MasterPassword,
    /// `POST /signup/email` is in flight.
    CreatingAccount,
    RecoverySheet,
    Connect,
    /// The account password is needed again for a fresh ticket.
    SignInAgain,
    /// The tab is at Cloudflare, or `/cf/provision` is in flight.
    Provisioning,
    ProvisionFailed,
    FirstSync,
    Done,
}

/// What the page must now do. Nothing else crosses back.
pub enum Effect {
    /// Send, then call the answer method named.
    SignUp(AccountRequest),
    SignIn(AccountRequest),
    /// Ask who is signed in at the account site; answered to `session_answer`.
    Session(AccountRequest),
    Provision(AccountRequest),
    /// Keep `tab_key` for this tab only and `sealed` in the browser, then go to `url` in this tab.
    Redirect {
        url: String,
        tab_key: Zeroizing<String>,
        sealed: String,
    },
    /// Delete the sealed redirect record.
    ForgetRedirect,
    None,
}

#[derive(Serialize, Deserialize, Clone)]
struct Checkpoint {
    stage: Stage,
    email: String,
    account_id: String,
    sync_worker: Option<String>,
    sheet: Option<Vec<u8>>,
    local_only: bool,
    #[serde(default)]
    left: bool,
    /// The account is that of the person signed in at the account site: no account password is ever asked here.
    #[serde(default)]
    from_session: bool,
    public_key: String,
    salt: String,
    kdf: Value,
    owner_claim: Value,
}

/// The recovery sheet's secrets and facts. Sealed at rest.
#[derive(Serialize, Deserialize)]
struct SheetSecret {
    recovery_code: String,
}

#[derive(Serialize, Deserialize)]
struct RedirectRecord {
    state: String,
    code_verifier: String,
    level1_session: String,
    expires_at: u64,
}

pub struct SignUpConfig {
    pub cloudflare_client_id: String,
    pub redirect_uri: String,
    pub worker_bundle_hashes: Value,
}

/// What the page draws.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View<'a> {
    pub stage: Stage,
    /// 1 to 3, as the screens count them.
    pub step: u8,
    pub email: &'a str,
    pub sync_address: Option<&'a str>,
    /// Signed in at the account site: a refused sign-in is mended there, not with a password here.
    pub from_session: bool,
    /// The vault stays in this browser until Cloudflare is connected.
    pub local_only: bool,
    pub error: Option<&'static str>,
    /// The new vault is open in this tab, so the lock rules apply (P0.4).
    pub keys_held: bool,
    /// The stable code of `error`; `other` where it has no code of its own.
    pub error_code: Option<&'static str>,
    /// What is known to be running or done while storage is set up. Cloudflare set-up is one request, so its steps are
    /// only ever reported done, together.
    pub progress: Vec<Progress>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Progress {
    /// `storage`, `service`, `cleanup` or `upload`.
    pub step: &'static str,
    /// `done`: only what is known to be finished is listed.
    pub state: &'static str,
}

pub struct SignUp {
    config: SignUpConfig,
    cp: Checkpoint,
    /// Held only between the account screen and the sign-in that follows.
    account_password: Option<Zeroizing<String>>,
    /// The account the account site's session named, until its vault is made.
    session_account: Option<String>,
    /// Held only while `/signup/email` is in flight.
    master: Option<Zeroizing<String>>,
    error: Option<&'static str>,
    error_code: Option<&'static str>,
    /// The first sync of this tab's sign-up sent everything.
    uploaded: bool,
}

impl SignUp {
    pub fn new(config: SignUpConfig) -> SignUp {
        SignUp {
            config,
            cp: Checkpoint {
                stage: Stage::Account,
                email: String::new(),
                account_id: String::new(),
                sync_worker: None,
                sheet: None,
                local_only: false,
                left: false,
                from_session: false,
                public_key: String::new(),
                salt: String::new(),
                kdf: Value::Null,
                owner_claim: Value::Null,
            },
            account_password: None,
            session_account: None,
            master: None,
            error: None,
            error_code: None,
            uploaded: false,
        }
    }

    /// Continue after a reload. A stage that waited on memory the reload lost returns to the screen that asks again.
    pub fn resume(config: SignUpConfig, checkpoint: &str) -> Result<SignUp> {
        let cp: Checkpoint = serde_json::from_str(checkpoint)
            .map_err(|_| CoreError::format("The stored setup is not readable."))?;
        let mut s = SignUp::new(config);
        s.cp = cp;
        s.cp.stage = match s.cp.stage {
            Stage::MasterPassword | Stage::CreatingAccount => Stage::Account,
            // Also a tab that left for Cloudflare: it is back without an answer unless `returned` says otherwise.
            Stage::SignInAgain | Stage::ProvisionFailed | Stage::Provisioning => Stage::Connect,
            other => other,
        };
        Ok(s)
    }

    /// What to store after every call. `None` before there is anything a reload must keep.
    pub fn checkpoint(&self) -> Result<Option<String>> {
        if self.cp.account_id.is_empty() {
            return Ok(None);
        }
        serde_json::to_string(&self.cp)
            .map(Some)
            .map_err(|_| CoreError::internal())
    }

    pub fn view(&self) -> View<'_> {
        let step = match self.cp.stage {
            Stage::Account | Stage::MasterPassword | Stage::CreatingAccount => 1,
            Stage::RecoverySheet => 2,
            _ => 3,
        };
        View {
            stage: self.cp.stage,
            step,
            email: &self.cp.email,
            sync_address: self.cp.sync_worker.as_deref(),
            from_session: self.cp.from_session,
            local_only: self.cp.local_only,
            error: self.error,
            keys_held: self.cp.stage == Stage::RecoverySheet,
            error_code: self.error_code,
            progress: self.progress(),
        }
    }

    fn progress(&self) -> Vec<Progress> {
        let upload = match self.cp.stage {
            // Whether an upload is under way or stopped is the sync's to say.
            Stage::FirstSync => None,
            Stage::Done if self.uploaded => Some("upload"),
            _ => return Vec::new(),
        };
        ["storage", "service", "cleanup"]
            .into_iter()
            .chain(upload)
            .map(|step| Progress {
                step,
                state: "done",
            })
            .collect()
    }

    fn at(&mut self, stages: &[Stage]) -> Result<()> {
        if stages.contains(&self.cp.stage) {
            self.error = None;
            self.error_code = None;
            Ok(())
        } else {
            Err(CoreError::invalid("That step is not the current one."))
        }
    }

    /// Record a refusal for the screen and stay at `stage`.
    fn refuse(&mut self, stage: Stage, error: CoreError) -> Effect {
        self.cp.stage = stage;
        self.error = Some(error.message());
        self.error_code = Some(error.reason().unwrap_or("other"));
        Effect::None
    }

    /// Start from the account site's session instead of an email and account password.
    pub fn session(&mut self) -> Result<Effect> {
        self.at(&[Stage::Account, Stage::MasterPassword])?;
        self.cp.stage = Stage::Account;
        Ok(Effect::Session(account::session()?))
    }

    pub fn session_answer(&mut self, status: u16, body: &str) -> Result<Effect> {
        self.at(&[Stage::Account])?;
        self.session_account = None;
        let (state, signed_in) = account::read_session(status, body);
        if let Some(error) = state.error() {
            return Ok(self.refuse(Stage::Account, error));
        }
        let signed_in = signed_in.ok_or_else(CoreError::internal)?;
        if signed_in.sync_worker.is_some() {
            // A second vault would never open what the first one holds.
            return Ok(self.refuse(
                Stage::Account,
                CoreError::new(Code::Conflict, "This account already has a vault."),
            ));
        }
        self.cp.email = signed_in.email.ok_or_else(CoreError::internal)?;
        self.cp.from_session = true;
        self.session_account = Some(signed_in.account_id);
        self.account_password = None;
        self.cp.stage = Stage::MasterPassword;
        Ok(Effect::None)
    }

    /// Does the master password make the vault at once, with [`SignUp::session_master_password`]?
    pub fn has_session_account(&self) -> bool {
        self.session_account.is_some()
    }

    /// Screen 2 after [`SignUp::session`]: the account exists, so the vault is made here and nothing is sent.
    pub fn session_master_password(
        &mut self,
        master: Zeroizing<String>,
        keys: &mut dyn KeyCeremony,
    ) -> Result<Effect> {
        self.at(&[Stage::MasterPassword])?;
        let account_id = self
            .session_account
            .clone()
            .ok_or_else(|| CoreError::invalid("Sign in to your account first."))?;
        if let Err(error) = keys.check_strength(&master) {
            return Ok(self.refuse(Stage::MasterPassword, error));
        }
        let effect = self.make_vault(account_id, master, keys)?;
        if self.cp.stage == Stage::RecoverySheet {
            self.session_account = None;
        }
        Ok(effect)
    }

    /// Screen 1: the level-1 email and account password. Also how the person goes back and changes them.
    pub fn account(&mut self, email: &str, account_password: &str) -> Result<Effect> {
        self.at(&[Stage::Account, Stage::MasterPassword])?;
        let email = match account::normalize_email(email) {
            Ok(email) => email,
            Err(error) => return Ok(self.refuse(Stage::Account, error)),
        };
        if account_password.chars().count() < account::MIN_ACCOUNT_PASSWORD_CHARS {
            return Ok(self.refuse(
                Stage::Account,
                CoreError::invalid("The account password needs at least 8 characters."),
            ));
        }
        self.account_password = Some(Zeroizing::new(account_password.to_string()));
        self.session_account = None;
        self.cp.from_session = false;
        self.cp.email = email;
        self.cp.stage = Stage::MasterPassword;
        Ok(Effect::None)
    }

    /// Screen 2: the master password. Refused if it is the account password or below the floor; nothing is created and
    /// no account is made until it passes. The account id comes first because the keys are derived with it (C1).
    pub fn master_password(
        &mut self,
        master: Zeroizing<String>,
        keys: &dyn KeyCeremony,
    ) -> Result<Effect> {
        self.at(&[Stage::MasterPassword])?;
        let Some(account_password) = self.account_password.clone() else {
            return Ok(self.refuse(
                Stage::Account,
                CoreError::invalid("Enter your email again."),
            ));
        };
        // Compared as the service would hash them, so two spellings of one password count as one.
        if account::account_pw_verifier(&self.cp.email, &master)?
            == account::account_pw_verifier(&self.cp.email, &account_password)?
        {
            return Ok(self.refuse(
                Stage::MasterPassword,
                CoreError::invalid(
                    "The master password must be different from the account password.",
                ),
            ));
        }
        // The floor comes before the account: a password that cannot make a vault must not make an account.
        if let Err(error) = keys.check_strength(&master) {
            return Ok(self.refuse(Stage::MasterPassword, error));
        }
        let request = account::signup_email(&self.cp.email, &account_password)?;
        self.master = Some(master);
        self.cp.stage = Stage::CreatingAccount;
        Ok(Effect::SignUp(request))
    }

    pub fn signup_answer(
        &mut self,
        status: u16,
        body: &str,
        keys: &mut dyn KeyCeremony,
    ) -> Result<Effect> {
        self.at(&[Stage::CreatingAccount])?;
        let master = self.master.take().ok_or_else(CoreError::internal)?;
        let account_id = match account::read_signup(status, body) {
            Ok(id) => id,
            Err(error) => {
                let back = if error.code() == Code::Conflict {
                    Stage::Account
                } else {
                    Stage::MasterPassword
                };
                return Ok(self.refuse(back, error));
            }
        };
        self.make_vault(account_id, master, keys)
    }

    fn make_vault(
        &mut self,
        account_id: String,
        master: Zeroizing<String>,
        keys: &mut dyn KeyCeremony,
    ) -> Result<Effect> {
        let created = keys.create_vault(&account_id, &master);
        drop(master);
        let created = match created {
            Ok(created) => created,
            Err(error) => {
                keys.discard_vault();
                return Ok(self.refuse(Stage::MasterPassword, error));
            }
        };
        let secret = SheetSecret {
            recovery_code: created.recovery_code.to_string(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&secret).map_err(|_| CoreError::internal())?);
        drop(Zeroizing::new(secret.recovery_code));
        self.cp.sheet = Some(keys.seal(&plain)?);
        self.cp.account_id = account_id;
        self.cp.public_key = created.public_key;
        self.cp.salt = created.salt;
        self.cp.kdf = created.kdf;
        self.cp.owner_claim = created.owner_claim;
        self.cp.stage = Stage::RecoverySheet;
        Ok(Effect::None)
    }

    /// The recovery code for the sheet. Kept sealed until setup completes (`first_sync_done`, `later`, or `leave`),
    /// so it survives a failed Cloudflare setup and page reload (P1.4), and readable only with the vault open.
    pub fn recovery_code(&self, keys: &dyn KeyCeremony) -> Result<Zeroizing<String>> {
        let sealed = self
            .cp
            .sheet
            .as_ref()
            .ok_or_else(|| CoreError::invalid("The recovery sheet is no longer kept."))?;
        let plain = keys.open(sealed)?;
        let secret: SheetSecret = serde_json::from_slice(&plain)
            .map_err(|_| CoreError::format("The stored recovery sheet is not readable."))?;
        Ok(Zeroizing::new(secret.recovery_code))
    }

    pub fn sheet_saved(&mut self) -> Result<Effect> {
        self.at(&[Stage::RecoverySheet])?;
        self.cp.stage = Stage::Connect;
        Ok(Effect::None)
    }

    /// "Do this later", or going on without sync after a failed setup.
    pub fn later(&mut self) -> Result<Effect> {
        self.at(&[Stage::Connect, Stage::SignInAgain, Stage::ProvisionFailed])?;
        self.cp.sheet = None;
        // A vault that already has its home keeps it: only an upgrade was put off.
        self.cp.local_only = self.cp.sync_worker.is_none();
        self.cp.stage = Stage::Done;
        self.account_password = None;
        Ok(Effect::ForgetRedirect)
    }

    /// The Connect button. Signs in for a level-1 session, then leaves for Cloudflare in this tab.
    /// Also supports upgrading an already-claimed Worker (`Stage::Done`, `!local_only`, P1.2).
    pub fn connect(&mut self) -> Result<Effect> {
        self.at(if self.cp.from_session {
            &[
                Stage::Connect,
                Stage::SignInAgain,
                Stage::ProvisionFailed,
                Stage::Done,
            ]
        } else {
            &[Stage::Connect, Stage::ProvisionFailed, Stage::Done]
        })?;
        if self.cp.from_session {
            self.cp.stage = Stage::SignInAgain;
            return Ok(Effect::SignIn(account::session()?));
        }
        // A level-1 session token is used once (Contracts v1.3), so every departure signs in for a fresh one.
        match &self.account_password {
            Some(password) => {
                let request = account::login_email(&self.cp.email, password, None)?;
                self.cp.stage = Stage::SignInAgain;
                Ok(Effect::SignIn(request))
            }
            None => {
                self.cp.stage = Stage::SignInAgain;
                Ok(Effect::None)
            }
        }
    }

    /// Re-run Cloudflare setup to upgrade an already-claimed vault Worker (P1.2).
    pub fn upgrade_worker(&mut self) -> Result<Effect> {
        self.at(&[Stage::Done, Stage::Connect])?;
        self.cp.stage = Stage::Connect;
        self.cp.left = false;
        self.connect()
    }

    /// The account password typed again after a reload, or with an authenticator code.
    pub fn sign_in_again(&mut self, account_password: &str, totp_code: &str) -> Result<Effect> {
        self.at(&[Stage::SignInAgain])?;
        if self.cp.from_session {
            return self.connect();
        }
        let request = account::login_email(&self.cp.email, account_password, Some(totp_code))?;
        self.account_password = Some(Zeroizing::new(account_password.to_string()));
        Ok(Effect::SignIn(request))
    }

    pub fn sign_in_answer(&mut self, status: u16, body: &str) -> Result<Effect> {
        self.at(&[Stage::SignInAgain])?;
        let answer = if self.cp.from_session {
            let (state, signed_in) = account::read_session(status, body);
            match (state.error(), signed_in) {
                (None, Some(signed_in)) => Ok(signed_in),
                (Some(error), _) => Err(error),
                (None, None) => Err(CoreError::internal()),
            }
        } else {
            account::read_login(status, body)
        };
        match answer {
            Ok(signed_in) if signed_in.account_id == self.cp.account_id => {
                if signed_in.level1_session.is_empty() {
                    return Ok(self.refuse(
                        Stage::SignInAgain,
                        CoreError::new(Code::Sync, app().service_silent),
                    ));
                }
                self.redirect(signed_in.level1_session, signed_in.session_expires_at)
            }
            Ok(_) => Ok(self.refuse(
                Stage::SignInAgain,
                CoreError::invalid("That sign-in belongs to another account.")
                    .because("other_account"),
            )),
            Err(error) => {
                self.account_password = None;
                Ok(self.refuse(Stage::SignInAgain, error))
            }
        }
    }

    fn redirect(&mut self, level1_session: Zeroizing<String>, expires_at: u64) -> Result<Effect> {
        let consent = ConsentRequest::new().map_err(|_| CoreError::internal())?;
        let url = consent
            .authorize_url(&self.config.cloudflare_client_id, &self.config.redirect_uri)
            .map_err(|_| CoreError::invalid("This build cannot connect to Cloudflare."))?;
        let record = RedirectRecord {
            state: consent.state,
            code_verifier: consent.code_verifier,
            level1_session: level1_session.to_string(),
            expires_at,
        };
        let plain = Zeroizing::new(serde_json::to_vec(&record).map_err(|_| CoreError::internal())?);
        let key = Zeroizing::new(random_array::<32>()?);
        let (nonce, body) = aead_seal(&key, app().cloudflare_redirect_aad.as_bytes(), &plain)?;
        let mut sealed = nonce.to_vec();
        sealed.extend_from_slice(&body);
        self.cp.local_only = false;
        self.uploaded = false;
        self.cp.stage = Stage::Provisioning;
        self.account_password = None;
        Ok(Effect::Redirect {
            url,
            tab_key: Zeroizing::new(BASE64URL_NOPAD.encode(key.as_slice())),
            sealed: BASE64URL_NOPAD.encode(&sealed),
        })
    }

    /// The tab is back from Cloudflare with `query`, after a reload. Needs no open vault.
    pub fn returned(
        &mut self,
        query: &str,
        tab_key: &str,
        sealed: &str,
        now_seconds: u64,
    ) -> Result<Effect> {
        self.at(&[Stage::Provisioning, Stage::Connect])?;
        let failed = |s: &mut SignUp, reason: &'static str, message: &'static str| {
            let error = CoreError::invalid(message).because(reason);
            s.refuse(Stage::ProvisionFailed, error);
            Ok(Effect::ForgetRedirect)
        };
        let Some(record) = open_redirect(tab_key, sealed) else {
            return failed(
                self,
                "lost_place",
                "This tab lost its place. Connect Cloudflare again.",
            );
        };
        let consent = ConsentRequest {
            state: record.state,
            code_verifier: record.code_verifier,
        };
        let code = match consent.code_from_return(query) {
            Ok(code) => code,
            Err(refusal) => {
                return failed(
                    self,
                    consent_reason(refusal, query),
                    "Cloudflare did not grant access. Connect again to retry.",
                )
            }
        };
        if record.expires_at <= now_seconds {
            return failed(
                self,
                "too_slow",
                "Too long passed at Cloudflare. Connect again.",
            );
        }
        let request = account::provision(&Provision {
            level1_session: &record.level1_session,
            oauth_code: &code,
            code_verifier: &consent.code_verifier,
            redirect_uri: &self.config.redirect_uri,
            worker_bundle_hashes: &self.config.worker_bundle_hashes,
            owner_claim: &self.cp.owner_claim,
            public_key: &self.cp.public_key,
            salt: &self.cp.salt,
            kdf: &self.cp.kdf,
        })?;
        drop(Zeroizing::new(record.level1_session));
        self.cp.stage = Stage::Provisioning;
        Ok(Effect::Provision(request))
    }

    pub fn provision_answer(&mut self, status: u16, body: &str) -> Result<Effect> {
        self.at(&[Stage::Provisioning])?;
        match account::read_provision(status, body) {
            Ok(origin) => {
                self.cp.sync_worker = Some(origin.as_str().to_string());
                self.cp.stage = Stage::FirstSync;
            }
            Err(error) => {
                self.refuse(Stage::ProvisionFailed, error);
            }
        }
        Ok(Effect::ForgetRedirect)
    }

    /// Answer to `POST /cf/provision`, sealing `sync_worker_url` immediately under the open vault
    /// when `core` is available so the Worker URL never needs to sit unsealed in browser storage.
    pub fn provision_answer_sealed(
        &mut self,
        status: u16,
        body: &str,
        core: &Core,
    ) -> Result<(Effect, Option<String>)> {
        let effect = self.provision_answer(status, body)?;
        let sealed = if self.cp.stage == Stage::FirstSync {
            Some(self.sealed_sync_address(core)?)
        } else {
            None
        };
        Ok((effect, sealed))
    }

    /// The pinned address the first sync must use.
    pub fn sync_origin(&self) -> Option<PinnedOrigin> {
        self.cp
            .sync_worker
            .as_deref()
            .and_then(|u| PinnedOrigin::parse(u).ok())
    }

    /// The address to keep for sync, sealed by the open vault of this sign-up.
    pub fn sealed_sync_address(&self, core: &Core) -> Result<String> {
        if self.cp.stage != Stage::FirstSync || core.account() != self.cp.account_id {
            return Err(CoreError::invalid("There is no first sync to run."));
        }
        core.seal_sync_address(&self.sync_origin().ok_or_else(CoreError::internal)?)
    }

    /// The person left the last screen: sign-up is not taken up again by itself.
    pub fn leave(&mut self) -> Result<Effect> {
        self.cp.sheet = None;
        self.cp.left = true;
        Ok(Effect::None)
    }

    /// "Turn on sync" on a vault that was kept on this device only.
    pub fn turn_on_sync(&mut self) -> Result<Effect> {
        self.at(&[Stage::Done, Stage::Connect])?;
        if self.cp.stage == Stage::Done && !self.cp.local_only {
            return Err(CoreError::invalid("Sync is already set up."));
        }
        self.cp.stage = Stage::Connect;
        self.cp.left = false;
        Ok(Effect::None)
    }

    pub fn first_sync_done(&mut self) -> Result<Effect> {
        self.at(&[Stage::FirstSync])?;
        self.cp.sheet = None;
        self.cp.stage = Stage::Done;
        self.uploaded = true;
        Ok(Effect::None)
    }
}

/// Why Cloudflare's answer carried no code this tab may use. Only the person saying no is `consent_denied`; an answer
/// that names no request is one that was left, and one for another request is one this tab cannot place.
fn consent_reason(refusal: ConnectError, query: &str) -> &'static str {
    let has = |wanted: &str| {
        query
            .trim_start_matches('?')
            .split('&')
            .any(|pair| pair.starts_with(wanted))
    };
    match refusal {
        ConnectError::Refused if has("error=access_denied") => "consent_denied",
        ConnectError::Refused if has("error=") => "cloudflare_unexpected",
        ConnectError::Refused => "consent_cancelled",
        _ if !has("state=") => "consent_cancelled",
        _ => "lost_place",
    }
}

/// Is a sign-up started whose last screen has not been left?
pub fn sign_up_pending(checkpoint: Option<&str>) -> bool {
    checkpoint
        .and_then(|c| serde_json::from_str::<Checkpoint>(c).ok())
        .is_some_and(|c| !c.left)
}

/// Does sign-up take the screen from a browser that holds a vault? Yes when the tab is back from Cloudflare, or the
/// vault is open and sign-up has not been left.
pub fn sign_up_takes_over(
    checkpoint: Option<&str>,
    has_redirect: bool,
    query: &str,
    unlocked: bool,
) -> bool {
    (has_redirect && !query.is_empty()) || (unlocked && sign_up_pending(checkpoint))
}

fn open_redirect(tab_key: &str, sealed: &str) -> Option<RedirectRecord> {
    let key = Zeroizing::new(BASE64URL_NOPAD.decode(tab_key.as_bytes()).ok()?);
    let key: &[u8; 32] = key.as_slice().try_into().ok()?;
    let sealed = BASE64URL_NOPAD.decode(sealed.as_bytes()).ok()?;
    if sealed.len() <= NONCE_LEN {
        return None;
    }
    let (nonce, body) = sealed.split_at(NONCE_LEN);
    let nonce: &[u8; NONCE_LEN] = nonce.try_into().ok()?;
    let plain = aead_open(key, app().cloudflare_redirect_aad.as_bytes(), nonce, body)?;
    serde_json::from_slice(&plain).ok()
}

#[cfg(test)]
#[path = "signup_tests.rs"]
mod tests;
