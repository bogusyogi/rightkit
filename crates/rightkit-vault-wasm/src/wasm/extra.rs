//! Bindings for the recovery passkey (`session_recovery.rs`), the Google / Apple redirect (`provider.rs`) and the
//! passkey-unlock enrolment (`prf_enroll.rs`).
use js_sys::JsString;
use wasm_bindgen::prelude::*;
use zeroize::Zeroizing;

use super::{request_json, thrown, SignInMachine, VaultCore};
use crate::error::CoreError;
use crate::prf_enroll::{PrfBegin, PrfEnrollment, PrfUnlockedBegin};

fn text(value: Zeroizing<String>) -> JsString {
    JsString::from(value.as_str())
}

#[wasm_bindgen]
impl VaultCore {
    /// `{ rpName, userId, userName, challenge, prfSalt }` for the recovery passkey's `create`.
    #[wasm_bindgen(js_name = recoveryPasskeyBegin)]
    pub fn recovery_passkey_begin(
        &self,
        sealed_address: Option<String>,
    ) -> Result<String, JsError> {
        self.inner
            .recovery_passkey_begin(sealed_address.as_deref())
            .map_err(thrown)
    }

    /// A password reset's new recovery code that the person has not confirmed seeing.
    #[wasm_bindgen(js_name = unshownRecoveryCode)]
    pub fn unshown_recovery_code(&self) -> Result<Option<String>, JsError> {
        self.inner
            .unshown_recovery_code()
            .map(|code| code.map(|code| code.as_str().to_string()))
            .map_err(thrown)
    }

    /// The person has seen it. Returns the delta to persist.
    #[wasm_bindgen(js_name = recoveryCodeShown)]
    pub fn recovery_code_shown(&mut self) -> Result<String, JsError> {
        self.inner.recovery_code_shown().map_err(thrown)
    }

    /// Store the wrap for the passkey's PRF output. Returns the delta to persist.
    #[wasm_bindgen(js_name = recoveryPasskeyFinish)]
    pub fn recovery_passkey_finish(
        &mut self,
        output: Vec<u8>,
        now_seconds: f64,
    ) -> Result<String, JsError> {
        self.inner
            .recovery_passkey_finish(Zeroizing::new(output), now_seconds)
            .map_err(thrown)
    }

    #[wasm_bindgen(js_name = recoveryPasskeyStatus)]
    pub fn recovery_passkey_status(&self) -> Result<bool, JsError> {
        self.inner.recovery_passkey_enabled().map_err(thrown)
    }
}

#[wasm_bindgen]
impl SignInMachine {
    /// `{ url, tabKey, sealed }` for "Continue with Google / Apple".
    #[wasm_bindgen(js_name = providerBegin)]
    pub fn provider_begin(
        provider: &str,
        client_id: &str,
        redirect_uri: &str,
    ) -> Result<JsString, JsError> {
        let r =
            crate::provider::provider_begin(provider, client_id, redirect_uri).map_err(thrown)?;
        Ok(text(Zeroizing::new(
            serde_json::json!({ "url": r.url, "tabKey": r.tab_key.as_str(), "sealed": r.sealed })
                .to_string(),
        )))
    }

    /// The provider's answer, once: the `POST /login/oauth` request. Give its answer to `accountAnswer`.
    #[wasm_bindgen(js_name = providerReturned)]
    pub fn provider_returned(
        callback: String,
        tab_key: String,
        sealed: &str,
    ) -> Result<JsString, JsError> {
        let callback = Zeroizing::new(callback);
        let tab_key = Zeroizing::new(tab_key);
        let r = crate::provider::provider_returned(&callback, &tab_key, sealed).map_err(thrown)?;
        request_json(&r.url, None, &r.body)
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasskeyNames {
    rp_name: String,
    user_label: String,
}

/// The passkey-unlock enrolment. `free()` drops it, and every key it holds.
#[wasm_bindgen]
#[derive(Default)]
pub struct PrfEnrollmentMachine {
    inner: PrfEnrollment,
}

#[wasm_bindgen]
impl PrfEnrollmentMachine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> PrfEnrollmentMachine {
        PrfEnrollmentMachine::default()
    }

    /// `names_json` is `{ rpName, userLabel }`.
    pub fn begin(
        &mut self,
        persisted_json: &str,
        password: String,
        device_record_json: Option<String>,
        sync_device_keys_json: Option<String>,
        names_json: &str,
        now_ms: f64,
    ) -> Result<String, JsError> {
        let password = Zeroizing::new(password);
        let names: PasskeyNames = serde_json::from_str(names_json)
            .map_err(|_| thrown(CoreError::invalid("The passkey names are not understood.")))?;
        self.inner
            .begin(
                PrfBegin {
                    persisted_json,
                    password,
                    device_record_json: device_record_json.as_deref(),
                    sync_device_keys_json: sync_device_keys_json.as_deref(),
                    rp_name: &names.rp_name,
                    user_label: &names.user_label,
                },
                now_ms,
            )
            .map_err(thrown)
    }

    /// `begin` for the open vault `core`, once, within a minute of its password unlock; else `password_required`.
    #[allow(clippy::too_many_arguments)]
    #[wasm_bindgen(js_name = beginUnlocked)]
    pub fn begin_unlocked(
        &mut self,
        core: &mut VaultCore,
        persisted_json: &str,
        device_record_json: Option<String>,
        sync_device_keys_json: Option<String>,
        names_json: &str,
        now_ms: f64,
    ) -> Result<String, JsError> {
        let names: PasskeyNames = serde_json::from_str(names_json)
            .map_err(|_| thrown(CoreError::invalid("The passkey names are not understood.")))?;
        self.inner
            .begin_unlocked(
                &mut core.inner,
                PrfUnlockedBegin {
                    persisted_json,
                    device_record_json: device_record_json.as_deref(),
                    sync_device_keys_json: sync_device_keys_json.as_deref(),
                    rp_name: &names.rp_name,
                    user_label: &names.user_label,
                },
                now_ms,
            )
            .map_err(thrown)
    }

    pub fn register(
        &mut self,
        credential_id: &str,
        output: Vec<u8>,
        now_ms: f64,
    ) -> Result<String, JsError> {
        self.inner
            .register(credential_id, Zeroizing::new(output), now_ms)
            .map_err(thrown)
    }

    /// The record to store.
    pub fn verify(&mut self, output: Vec<u8>, now_ms: f64) -> Result<String, JsError> {
        self.inner
            .verify(Zeroizing::new(output), now_ms)
            .map_err(thrown)
    }

    #[wasm_bindgen(js_name = remainingMs)]
    pub fn remaining_ms(&self, now_ms: f64) -> f64 {
        self.inner.remaining_ms(now_ms) as f64
    }

    pub fn reset(&mut self) {
        self.inner.reset();
    }
}
