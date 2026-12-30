//! Turning on passkey (PRF) unlock for a remembered browser, as one state machine: `begin` (the master password opens the
//! vault), `register` (the first PRF output seals), `verify` (a second, fresh output must open both). Only `verify`
//! returns the record to store. A step out of order, a late step or a failed one drops everything held, keys included.
//! `begin_unlocked` starts from a vault already open with the password a moment ago, without asking for it again:
//! one start for one password, however that start ends.
#![deny(unsafe_code)]

use data_encoding::BASE64URL_NOPAD;
use serde::Deserialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::crypt::{hex_encode, random_array};
use crate::error::{Code, CoreError, Result};
use crate::prf::{self, PrfInput, VaultSeal};
use crate::session::{seconds, Core};
use rightkit_password_vault::RootKey;

/// How long the master password's core may be held before the steps must be done.
pub const PRF_WINDOW_MS: u64 = 2 * 60_000;
const MAX_PASSWORD_CHARS: usize = 1024;

/// The stored records and names `begin` reads. The records are the browser's own, as stored.
pub struct PrfBegin<'a> {
    pub persisted_json: &'a str,
    pub password: Zeroizing<String>,
    /// The enrollment database's device record, if there is one.
    pub device_record_json: Option<&'a str>,
    /// The sealed device keys of the vault store's sync records, if there are any.
    pub sync_device_keys_json: Option<&'a str>,
    pub rp_name: &'a str,
    pub user_label: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceRecordWire {
    account: String,
    device_id: String,
    keys: Value,
}

/// What `begin_unlocked` reads beside the open vault.
pub struct PrfUnlockedBegin<'a> {
    pub persisted_json: &'a str,
    pub device_record_json: Option<&'a str>,
    pub sync_device_keys_json: Option<&'a str>,
    pub rp_name: &'a str,
    pub user_label: &'a str,
}

struct Held {
    account: String,
    device_id: String,
    root: RootKey,
    persisted_json: Zeroizing<String>,
    device_keys_json: Option<String>,
    prf_salt: String,
    kdf_salt: String,
    deadline_ms: u64,
}

struct Sealed {
    held: Held,
    credential_id: String,
    envelope_json: String,
    canary_json: String,
}

#[derive(Default)]
enum Step {
    #[default]
    Idle,
    Begun(Box<Held>),
    Registered(Box<Sealed>),
}

#[derive(Default)]
pub struct PrfEnrollment {
    step: Step,
}

fn expired() -> CoreError {
    CoreError::new(
        Code::Expired,
        "Passkey set-up took too long or lost its place. Start again.",
    )
}

fn unsupported() -> CoreError {
    CoreError::new(
        Code::Unsupported,
        "This passkey cannot unlock the vault. Use another one.",
    )
}

fn context(held: &Held, credential_id: &str, purpose: &str) -> String {
    json!({
        "version": 1,
        "account": held.account.as_str(),
        "deviceId": held.device_id.as_str(),
        "credentialId": credential_id,
        "purpose": purpose,
    })
    .to_string()
}

impl PrfEnrollment {
    /// Drop whatever is held.
    pub fn reset(&mut self) {
        self.step = Step::Idle;
    }

    /// How long the held material still lives. Zero when nothing is held or it is overdue.
    pub fn remaining_ms(&self, now_ms: f64) -> u64 {
        let deadline = match &self.step {
            Step::Idle => return 0,
            Step::Begun(held) => held.deadline_ms,
            Step::Registered(sealed) => sealed.held.deadline_ms,
        };
        seconds(now_ms).map_or(0, |now| deadline.saturating_sub(now))
    }

    /// Returns the WebAuthn create options: `{rpName, userId, userName, challenge, prfSalt}`.
    pub fn begin(&mut self, input: PrfBegin<'_>, now_ms: f64) -> Result<String> {
        self.reset();
        let now = seconds(now_ms)?;
        if input.password.is_empty() || input.password.chars().count() > MAX_PASSWORD_CHARS {
            return Err(CoreError::invalid("Enter the master password."));
        }
        let core = Core::open(input.persisted_json, input.password)?;
        self.hold(
            &core,
            PrfUnlockedBegin {
                persisted_json: input.persisted_json,
                device_record_json: input.device_record_json,
                sync_device_keys_json: input.sync_device_keys_json,
                rp_name: input.rp_name,
                user_label: input.user_label,
            },
            now,
        )
    }

    /// [`PrfEnrollment::begin`] for a vault the master password opened within the last
    /// [`crate::PASSWORD_FRESH_MS`]; otherwise `password_required`. A successful start uses that unlock up; a refused
    /// one does not.
    pub fn begin_unlocked(
        &mut self,
        core: &mut Core,
        input: PrfUnlockedBegin<'_>,
        now_ms: f64,
    ) -> Result<String> {
        self.reset();
        let now = seconds(now_ms)?;
        core.require_fresh_password(now)?;
        let options = self.hold(core, input, now)?;
        core.use_up_password();
        Ok(options)
    }

    fn hold(&mut self, core: &Core, input: PrfUnlockedBegin<'_>, now: u64) -> Result<String> {
        let root = core.password_root()?;
        let record = input
            .device_record_json
            .and_then(|json| serde_json::from_str::<DeviceRecordWire>(json).ok())
            .filter(|r| r.account == core.account() && r.device_id == core.device_id());
        let device_keys_json = match record {
            Some(record) => Some(record.keys.to_string()),
            // A browser that made its vault holds its sealed device keys in the sync records.
            None => input.sync_device_keys_json.map(str::to_string),
        };
        let prf_salt = hex_encode(&random_array::<32>()?);
        let device: String = core.device_id().chars().take(12).collect();
        let options = json!({
            "rpName": input.rp_name,
            "userId": BASE64URL_NOPAD.encode(&random_array::<16>()?),
            "userName": format!("{} {device}", input.user_label),
            "challenge": BASE64URL_NOPAD.encode(&random_array::<32>()?),
            "prfSalt": prf_salt.as_str(),
        })
        .to_string();
        self.step = Step::Begun(Box::new(Held {
            account: core.account().to_string(),
            device_id: core.device_id().to_string(),
            root,
            persisted_json: Zeroizing::new(input.persisted_json.to_string()),
            device_keys_json,
            prf_salt,
            kdf_salt: hex_encode(&random_array::<32>()?),
            deadline_ms: now.saturating_add(PRF_WINDOW_MS),
        }));
        Ok(options)
    }

    /// Seal under the first PRF output. Returns `{verifyChallenge}`.
    pub fn register(
        &mut self,
        credential_id: &str,
        output: Zeroizing<Vec<u8>>,
        now_ms: f64,
    ) -> Result<String> {
        let step = core::mem::take(&mut self.step);
        let now = seconds(now_ms)?;
        let Step::Begun(held) = step else {
            return Err(expired());
        };
        if now > held.deadline_ms {
            return Err(expired());
        }
        // The context parser checks the credential id and the output's length.
        let canary_context = context(&held, credential_id, "canary");
        let canary_json = prf::canary_seal(&PrfInput {
            output: &output,
            context_json: &canary_context,
            kdf_salt_hex: &held.kdf_salt,
        })?;
        let vault_context = context(&held, credential_id, "vault");
        let envelope_json = prf::seal_vault(
            &PrfInput {
                output: &output,
                context_json: &vault_context,
                kdf_salt_hex: &held.kdf_salt,
            },
            &VaultSeal {
                root: held.root.expose(),
                device_keys_json: held.device_keys_json.as_deref(),
                account: &held.account,
                device_id: Some(&held.device_id),
            },
        )?;
        drop(output);
        let answer = json!({ "verifyChallenge": BASE64URL_NOPAD.encode(&random_array::<32>()?) })
            .to_string();
        self.step = Step::Registered(Box::new(Sealed {
            held: *held,
            credential_id: credential_id.to_string(),
            envelope_json,
            canary_json,
        }));
        Ok(answer)
    }

    /// A second, fresh output must open the canary and the stored vault. Returns the record to store.
    pub fn verify(&mut self, output: Zeroizing<Vec<u8>>, now_ms: f64) -> Result<String> {
        let step = core::mem::take(&mut self.step);
        let now = seconds(now_ms)?;
        let Step::Registered(sealed) = step else {
            return Err(expired());
        };
        let held = &sealed.held;
        if now > held.deadline_ms {
            return Err(expired());
        }
        let canary_context = context(held, &sealed.credential_id, "canary");
        let canary = PrfInput {
            output: &output,
            context_json: &canary_context,
            kdf_salt_hex: &held.kdf_salt,
        };
        if !prf::canary_open(&canary, &sealed.canary_json)? {
            return Err(unsupported());
        }
        let vault_context = context(held, &sealed.credential_id, "vault");
        let trial = PrfInput {
            output: &output,
            context_json: &vault_context,
            kdf_salt_hex: &held.kdf_salt,
        };
        Core::open_with_prf(&held.persisted_json, &trial, &sealed.envelope_json).map_err(
            |error| match error.code() {
                Code::UnlockFailed | Code::StalePrf => unsupported(),
                _ => error,
            },
        )?;
        let envelope: Value =
            serde_json::from_str(&sealed.envelope_json).map_err(|_| CoreError::internal())?;
        Ok(json!({
            "version": 1,
            "account": held.account.as_str(),
            "deviceId": held.device_id.as_str(),
            "credentialId": sealed.credential_id.as_str(),
            "prfSalt": held.prf_salt.as_str(),
            "kdfSalt": held.kdf_salt.as_str(),
            "envelope": envelope,
            "createdAt": now / 1000,
        })
        .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "correct horse battery staple";

    fn unlocked_begin(
        machine: &mut PrfEnrollment,
        core: &mut Core,
        persisted: &str,
        now_ms: f64,
    ) -> Result<()> {
        let input = PrfUnlockedBegin {
            persisted_json: persisted,
            device_record_json: None,
            sync_device_keys_json: None,
            rp_name: "Ward",
            user_label: "Ward",
        };
        machine.begin_unlocked(core, input, now_ms).map(|_| ())
    }

    #[test]
    fn without_the_password_only_within_a_minute_of_it() -> Result<()> {
        let kdf = r#"{"memoryKib":65536,"iterations":3,"lanes":1}"#;
        let (_, persisted) = Core::create(
            Zeroizing::new(PASSWORD.to_string()),
            kdf,
            "dev_made_up",
            1.0,
        )?;
        let password = || Zeroizing::new(PASSWORD.to_string());
        let opened = || Core::open_at(&persisted, password(), 1000.0);
        let mut core = opened()?;
        let mut machine = PrfEnrollment::default();
        unlocked_begin(&mut machine, &mut core, &persisted, 1_060_000.0)?;
        machine.register("cred", output(7), 1_060_001.0)?;
        machine.verify(output(7), 1_060_002.0)?;
        let mut stale = opened()?;
        assert_eq!(
            code(unlocked_begin(
                &mut machine,
                &mut stale,
                &persisted,
                1_060_001.0
            )),
            Some(Code::PasswordRequired)
        );
        // A clock set back to before the unlock is too late, within the same second as well. The refusal uses
        // nothing up.
        let mut later = Core::open_at(&persisted, password(), 1000.9)?;
        assert_eq!(
            code(unlocked_begin(
                &mut machine,
                &mut later,
                &persisted,
                1_000_500.0
            )),
            Some(Code::PasswordRequired)
        );
        unlocked_begin(&mut machine, &mut later, &persisted, 1_000_901.0)?;
        // Opened without a time, as after a passkey unlock: nothing says when the password was given.
        let mut untimed = Core::open(&persisted, password())?;
        assert_eq!(
            code(unlocked_begin(&mut machine, &mut untimed, &persisted, NOW)),
            Some(Code::PasswordRequired)
        );
        core.lock();
        assert_eq!(
            code(unlocked_begin(&mut machine, &mut core, &persisted, NOW)),
            Some(Code::Locked)
        );
        Ok(())
    }

    #[test]
    fn one_password_allows_one_start_however_it_ends() -> Result<()> {
        let kdf = r#"{"memoryKib":65536,"iterations":3,"lanes":1}"#;
        let (mut made, persisted) = Core::create(
            Zeroizing::new(PASSWORD.to_string()),
            kdf,
            "dev_made_up",
            1000.0,
        )?;
        let opened = || Core::open_at(&persisted, Zeroizing::new(PASSWORD.to_string()), 1000.0);
        let mut machine = PrfEnrollment::default();
        // Refused before any step: the unlock is still there to use.
        assert!(unlocked_begin(&mut machine, &mut made, &persisted, f64::NAN).is_err());
        unlocked_begin(&mut machine, &mut made, &persisted, NOW)?;
        // Aborted.
        machine.reset();
        assert_eq!(
            code(unlocked_begin(&mut machine, &mut made, &persisted, NOW)),
            Some(Code::PasswordRequired)
        );
        // Failed.
        let mut failed = opened()?;
        unlocked_begin(&mut machine, &mut failed, &persisted, NOW)?;
        assert_eq!(code(machine.verify(output(7), NOW)), Some(Code::Expired));
        assert_eq!(
            code(unlocked_begin(&mut machine, &mut failed, &persisted, NOW)),
            Some(Code::PasswordRequired)
        );
        // Expired.
        let mut late = opened()?;
        unlocked_begin(&mut machine, &mut late, &persisted, NOW)?;
        assert_eq!(
            code(machine.register("cred", output(7), LATE)),
            Some(Code::Expired)
        );
        assert_eq!(
            code(unlocked_begin(&mut machine, &mut late, &persisted, NOW)),
            Some(Code::PasswordRequired)
        );
        Ok(())
    }
    const NOW: f64 = 1_000_000.0;
    const LATE: f64 = NOW + PRF_WINDOW_MS as f64 + 1.0;

    fn output(byte: u8) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(vec![byte; 32])
    }

    fn begun(machine: &mut PrfEnrollment, persisted: &str) -> Result<()> {
        machine
            .begin(
                PrfBegin {
                    persisted_json: persisted,
                    password: Zeroizing::new(PASSWORD.to_string()),
                    device_record_json: None,
                    sync_device_keys_json: None,
                    rp_name: "Ward",
                    user_label: "Ward",
                },
                NOW,
            )
            .map(|_| ())
    }

    fn code<T>(result: Result<T>) -> Option<Code> {
        result.err().map(|e| e.code())
    }

    #[test]
    fn steps_out_of_order_or_late_are_refused_and_drop_everything() -> Result<()> {
        let kdf = r#"{"memoryKib":65536,"iterations":3,"lanes":1}"#;
        let (_, persisted) = Core::create(
            Zeroizing::new(PASSWORD.to_string()),
            kdf,
            "dev_made_up",
            1.0,
        )?;
        let mut machine = PrfEnrollment::default();
        assert_eq!(
            code(machine.register("cred", output(7), NOW)),
            Some(Code::Expired)
        );
        begun(&mut machine, &persisted)?;
        assert_eq!(code(machine.verify(output(7), NOW)), Some(Code::Expired));
        // The refusal dropped the held core: the step that was next no longer runs.
        assert_eq!(
            code(machine.register("cred", output(7), NOW)),
            Some(Code::Expired)
        );
        begun(&mut machine, &persisted)?;
        assert_eq!(
            code(machine.register("cred", output(7), LATE)),
            Some(Code::Expired)
        );
        begun(&mut machine, &persisted)?;
        machine.register("cred", output(7), NOW)?;
        assert_eq!(code(machine.verify(output(7), LATE)), Some(Code::Expired));
        begun(&mut machine, &persisted)?;
        machine.register("cred", output(7), NOW)?;
        assert_eq!(
            code(machine.verify(output(8), NOW)),
            Some(Code::Unsupported)
        );
        assert_eq!(machine.remaining_ms(NOW), 0);
        begun(&mut machine, &persisted)?;
        machine.register("cred", output(7), NOW)?;
        let record = machine.verify(output(7), NOW)?;
        assert!(record.contains("\"credentialId\":\"cred\""), "{record}");
        assert_eq!(code(machine.verify(output(7), NOW)), Some(Code::Expired));
        Ok(())
    }
}
