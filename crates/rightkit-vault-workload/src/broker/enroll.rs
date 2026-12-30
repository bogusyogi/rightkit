//! The machine's half of enrolling it from the owner's app.
//!
//! Four messages cross between the machine and the app, by copy and paste or any channel the owner trusts to deliver them
//! whole. The host shows them and reads the answers; this module decides.
//!
//! ```text
//!   this machine                                              the owner's app
//!   new keys (Ed25519 + X25519), a secret nonce
//!   1. request  { label, request: {account, keys, commit} } ---------->
//!                              <-----------  2. offer { approver id, root id, nonce }
//!   3. reveal   { reveal: {nonce} } ---------------------------------->  checks the commitment
//!   both sides show the same six digits; the owner types this machine's digits in the app, and types the
//!   app's digits here (three tries each)
//!                              <-----------  4. package { signed credential, sealed shares }
//! ```
//!
//! This is the `rk-pair/1` short-code ceremony `rightkit-vault-sync` runs for a new device, used for what it proves and
//! nothing more: that the keys the app is about to give a credential to are the keys on this machine, and that the owner
//! key this machine pins is the one the owner's app holds. It adds no roster entry and shares no vault key; the account
//! name is [`PAIRING_ACCOUNT`], which no roster account has.
//!
//! The keys are generated here and are never derived from anything of the owner's. They are written only after the package
//! has been checked, and the package last: a half-finished enrolment leaves no package, so the machine is not enrolled.
use std::io::{BufRead, Read, Write};
use std::path::Path;

use rightkit_vault_sync::{DeviceId, KemKey, NewDeviceSession, PairingOffer, MAX_WRONG_CODES};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::state::{self, Issuer, Keys, StateDir};
use crate::credential::{Body, CLOCK_SKEW_SECS};
use crate::package::Package;
use crate::text::{hex_array, hex_decode, is_display_name, random_array};
use crate::{OFFER_FORMAT, PAIRING_ACCOUNT, REQUEST_FORMAT, REVEAL_FORMAT};

/// The longest message the host should read for this ceremony (a package is one line).
pub const MAX_MESSAGE_BYTES: u64 = 4 * 1024 * 1024 + 44 * 1024;

/// What an enrolled machine holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enrolled {
    /// The owner's name for the machine.
    pub label: String,
    /// The credential's id.
    pub credential: String,
    /// When it ends, in unix seconds.
    pub expires_at: u64,
}

/// One enrolment in progress. Dropping it leaves nothing on disk.
pub struct Enrollment {
    keys: Keys,
    session: NewDeviceSession,
    request: String,
    offer: Option<PairingOffer>,
}

fn fresh_keys() -> Result<Keys, String> {
    let sign = Zeroizing::new(random_array::<32>().map_err(str::to_string)?);
    let enc = Zeroizing::new(random_array::<32>().map_err(str::to_string)?);
    Keys::from_seeds(sign, enc)
}

fn read_offer(text: &str) -> Result<PairingOffer, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| "the offer is not readable".to_string())?;
    if value.get("format").and_then(Value::as_str) != Some(OFFER_FORMAT) {
        return Err("that is not an offer from the owner's app".to_string());
    }
    value
        .get("offer")
        .cloned()
        .and_then(|offer| serde_json::from_value::<PairingOffer>(offer).ok())
        .ok_or_else(|| "the offer is not readable".to_string())
}

/// Checks the package against everything this machine knows, and returns the credential's body.
fn check_package(
    package: &Package,
    keys: &Keys,
    offer: &PairingOffer,
    root: &DeviceId,
    now: u64,
) -> Result<(Body, Issuer), String> {
    let sign_key = hex_array::<32>(&package.issuer_sign_key)
        .ok_or_else(|| "the package names no valid owner key".to_string())?;
    let enc_key = kem_key(&package.issuer_enc_key)
        .ok_or_else(|| "the package names no valid owner key".to_string())?;
    let issuer = Issuer::new(sign_key, enc_key);
    // The short code authenticated the approver's device id. The keys must be the ones that id was made from.
    if issuer.id != offer.approver || &issuer.id != root {
        return Err(
            "the package is not from the owner device the codes were compared with".to_string(),
        );
    }
    let body = Body::open(&package.credential, &issuer.sign_key).map_err(str::to_string)?;
    if body.issuer != issuer.id.as_str() {
        return Err("the credential names another owner".to_string());
    }
    if body.workload != keys.device.id().as_str()
        || hex_array::<32>(&body.workload_sign_key) != Some(keys.device.sign_public())
        || kem_key(&body.workload_enc_key) != Some(keys.device.enc_public())
    {
        return Err("the credential is for another machine".to_string());
    }
    if body.issued_at > now.saturating_add(CLOCK_SKEW_SECS) {
        return Err(
            "the credential was issued in the future: check this machine's clock".to_string(),
        );
    }
    if now >= body.expires_at {
        return Err("the credential has already expired".to_string());
    }
    // Every share must be the exact blob the signature covers and must open for this machine.
    for spec in &body.shares {
        package
            .open_share(&body, spec, &keys.enc_seed)
            .map_err(str::to_string)?;
    }
    Ok((body, issuer))
}

fn remove_if_present(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{} could not be removed: {e}", path.display())),
    }
}

fn refuse_enrolled(dir: &StateDir) -> Result<(), String> {
    if dir.package_file().exists() {
        return Err(format!(
            "{} exists: this machine is already enrolled. Remove the state directory to enroll again.",
            dir.package_file().display()
        ));
    }
    Ok(())
}

impl Enrollment {
    /// Makes this machine's keys and its request. `label` is 1 to 80 letters, digits, spaces or `. _ : @ -`.
    pub fn start(dir: &StateDir, label: &str) -> Result<Enrollment, String> {
        if !is_display_name(label, 80) {
            return Err(
                "the label must be 1 to 80 letters, digits, spaces or . _ : @ -".to_string(),
            );
        }
        dir.ensure()?;
        refuse_enrolled(dir)?;
        let keys = fresh_keys()?;
        let (session, request) =
            NewDeviceSession::start(&keys.device, PAIRING_ACCOUNT).map_err(|e| e.to_string())?;
        let request =
            json!({ "format": REQUEST_FORMAT, "label": label, "request": request }).to_string();
        Ok(Enrollment {
            keys,
            session,
            request,
            offer: None,
        })
    }

    /// Message 1, for the owner's app.
    pub fn request(&self) -> &str {
        &self.request
    }

    /// Takes message 2. Returns message 3 and the six digits this machine shows.
    pub fn receive_offer(&mut self, text: &str) -> Result<(String, String), String> {
        let offer = read_offer(text)?;
        let (reveal, code) = self
            .session
            .receive_offer(&offer)
            .map_err(|e| e.to_string())?;
        self.offer = Some(offer);
        let message = json!({ "format": REVEAL_FORMAT, "reveal": reveal }).to_string();
        Ok((message, code))
    }

    /// The digits the app shows, as typed here, and whether they match. After [`MAX_WRONG_CODES`]
    /// wrong tries the session refuses every further code, and [`Self::finish`] refuses without a confirmed one, so the
    /// enrolment must be started again.
    pub fn confirm_code(&mut self, typed: &str) -> bool {
        self.session.confirm_code(typed).is_ok()
    }

    /// Takes message 4, checks it and enrols the machine: the keys go to `key_file`, the rest into `dir`.
    pub fn finish(
        &self,
        dir: &StateDir,
        key_file: &Path,
        text: &str,
        now: u64,
    ) -> Result<Enrolled, String> {
        // Only after the codes matched is the approver's root device available (it is what the codes authenticated).
        let root = self.session.root().map_err(|e| e.to_string())?;
        let offer = self.offer.as_ref().ok_or("no offer was received")?;
        let package = Package::parse(text).map_err(str::to_string)?;
        let (body, issuer) = check_package(&package, &self.keys, offer, root, now)?;
        refuse_enrolled(dir)?;

        // The vault of an earlier enrolment cannot be opened with the new keys; its files go with it.
        remove_if_present(&dir.vault_file())?;
        remove_if_present(&dir.wrapped_key_file())?;
        remove_if_present(&dir.revocations_file())?;
        remove_if_present(&dir.seen_tokens_file())?;
        remove_if_present(&dir.tokens_file())?;
        state::save_keys(key_file, &self.keys)?;
        state::save_issuer(&dir.issuer_file(), &issuer)?;
        state::write_private(&dir.package_file(), text.as_bytes())?;
        Ok(Enrolled {
            label: body.label,
            credential: body.id,
            expires_at: body.expires_at,
        })
    }
}

/// What the person at the terminal reads during [`enroll_interactive`], in this order. Each is printed on its own line,
/// except [`code`](Self::code), which the six digits follow on the same line.
pub struct EnrollPrompts<'a> {
    /// Before message 1.
    pub request: &'a str,
    /// Asks for message 2.
    pub offer: &'a str,
    /// Before message 3.
    pub reveal: &'a str,
    /// Leads this machine's six digits, with any space it needs.
    pub code: &'a str,
    /// Says what to do with those digits.
    pub compare: &'a str,
    /// Asks for the app's six digits.
    pub confirm: &'a str,
    /// The digits typed do not match.
    pub mismatch: &'a str,
    /// The error once every try is used.
    pub refused: &'a str,
    /// Asks for message 4.
    pub package: &'a str,
}

fn say(output: &mut impl Write, line: &str) -> Result<(), String> {
    writeln!(output, "{line}").map_err(|e| format!("the output could not be written: {e}"))
}

fn kem_key(hex: &str) -> Option<KemKey> {
    hex_decode(hex).and_then(|bytes| KemKey::from_bytes(&bytes).ok())
}

/// `@/path` is the package read from that file. A terminal cuts a typed line at 4,095 bytes and a package is longer than
/// that, so a person gives its path. What the file holds is checked like a pasted line: it must carry the owner's
/// signature.
fn from_file(line: String) -> Result<String, String> {
    let Some(path) = line.strip_prefix('@') else {
        return Ok(line);
    };
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| Read::take(file, MAX_MESSAGE_BYTES).read_to_string(&mut text))
        .map_err(|e| format!("{path}: {e}"))?;
    Ok(text.trim().to_string())
}

/// One line of the person's, trimmed, at most [`MAX_MESSAGE_BYTES`]. An end of input is an error: enrolling needs a
/// person.
fn ask_line(
    input: &mut impl BufRead,
    output: &mut impl Write,
    prompt: &str,
) -> Result<String, String> {
    say(output, prompt)?;
    let mut line = String::new();
    let read = Read::take(&mut *input, MAX_MESSAGE_BYTES)
        .read_line(&mut line)
        .map_err(|e| format!("standard input could not be read: {e}"))?;
    if read == 0 {
        return Err("standard input ended before the enrollment was finished".to_string());
    }
    Ok(line.trim().to_string())
}

/// The whole enrolment with a person at a terminal: the four messages in order, the app's digits asked for within the
/// attempt budget, and the package checked at the time it arrives.
pub fn enroll_interactive(
    dir: &StateDir,
    key_file: &Path,
    label: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
    prompts: &EnrollPrompts<'_>,
) -> Result<Enrolled, String> {
    let mut enrollment = Enrollment::start(dir, label)?;
    say(output, prompts.request)?;
    say(output, enrollment.request())?;

    let offer = ask_line(input, output, prompts.offer)?;
    let (reveal, code) = enrollment.receive_offer(&offer)?;
    say(output, prompts.reveal)?;
    say(output, &reveal)?;
    say(output, &format!("{}{code}", prompts.code))?;
    say(output, prompts.compare)?;

    let mut confirmed = false;
    for _ in 0..MAX_WRONG_CODES {
        confirmed = enrollment.confirm_code(&ask_line(input, output, prompts.confirm)?);
        if confirmed {
            break;
        }
        say(output, prompts.mismatch)?;
    }
    if !confirmed {
        return Err(prompts.refused.to_string());
    }

    let package = from_file(ask_line(input, output, prompts.package)?)?;
    // The clock is read now, not at the start: the credential is issued while the ceremony runs.
    enrollment.finish(dir, key_file, &package, super::unix_now())
}

#[cfg(test)]
mod from_file_tests {
    use super::*;

    #[test]
    fn a_long_package_is_given_as_a_file_and_a_pasted_one_as_itself() -> Result<(), String> {
        let path = std::env::temp_dir().join(format!("rkvw-package-{}", std::process::id()));
        let long = "x".repeat(20_000);
        std::fs::write(&path, format!("{long}\n")).map_err(|e| e.to_string())?;
        assert_eq!(from_file(format!("@{}", path.display()))?, long);
        assert_eq!(from_file("{}".to_string())?, "{}");
        assert!(from_file("@/no/such/file".to_string()).is_err());
        std::fs::remove_file(&path).map_err(|e| e.to_string())
    }
}
