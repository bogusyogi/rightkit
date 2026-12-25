//! The JNI glue of a phone password provider: reading arguments, finding the vault file, and returning the
//! `rightkit-vault-provider` envelope to Java. The `#[no_mangle]` exports are
//! [`export_vault_jni!`](crate::export_vault_jni); the app keeps its [`Layout`].
//!
//! The root key and secrets are copied into zeroizing buffers. A Java `String` cannot be wiped, and the Java `byte[]` of
//! a root key is the Kotlin side's to wipe.

use std::path::PathBuf;

use jni::objects::{JByteArray, JObject, JString};
use jni::{Env, EnvUnowned, Outcome};
use rightkit_vault_provider::{ops, Failure, Layout};
use serde_json::Value;
use zeroize::Zeroizing;

fn bad_argument() -> Failure {
    Failure::malformed("argument")
}

fn not_initialised() -> Failure {
    Failure::new("not_initialised", "RightKit.init has not run")
}

/// The vault file under the app's files directory, or `not_initialised` before `RightKit.init`.
pub fn vault_path(layout: &Layout) -> Result<PathBuf, Failure> {
    let handle = crate::handle().map_err(|_| not_initialised())?;
    let files_dir = PathBuf::from(handle.paths().files_dir.clone());
    Ok(layout.vault_path(&files_dir))
}

/// A Java string argument.
pub fn string_of(env: &Env<'_>, value: &JString<'_>) -> Result<String, Failure> {
    value.try_to_string(env).map_err(|_| bad_argument())
}

/// A Java byte array argument holding a key, in a buffer that zeroes itself.
pub fn key_of(env: &Env<'_>, value: &JByteArray<'_>) -> Result<Zeroizing<Vec<u8>>, Failure> {
    env.convert_byte_array(value)
        .map(Zeroizing::new)
        .map_err(|_| bad_argument())
}

/// Runs `work` in the native method's frame and returns its JSON envelope as a Java string, or null when the native side
/// failed (a JNI error or a panic).
pub fn answer<'local>(
    env: &mut EnvUnowned<'local>,
    work: impl FnOnce(&mut Env<'local>) -> Result<Value, Failure>,
) -> JObject<'local> {
    let outcome = env
        .with_env(|env| -> jni::errors::Result<JObject<'local>> {
            let text = ops::envelope(work(&mut *env));
            Ok(JObject::from(env.new_string(text)?))
        })
        .into_outcome();
    match outcome {
        Outcome::Ok(object) => object,
        Outcome::Err(_) | Outcome::Panic(_) => JObject::null(),
    }
}

/// [`answer`] for a secret: the envelope is built in a buffer that zeroes itself, so no Rust copy is kept. The copy `jni`
/// makes to build the Java string, and that string, cannot be wiped; the Kotlin side must not keep it.
pub fn answer_secret<'local>(
    env: &mut EnvUnowned<'local>,
    work: impl FnOnce(&mut Env<'local>) -> Result<Zeroizing<Vec<u8>>, Failure>,
) -> JObject<'local> {
    let outcome = env
        .with_env(|env| -> jni::errors::Result<JObject<'local>> {
            let reply = ops::envelope_secret(work(&mut *env));
            match std::str::from_utf8(reply.as_slice()) {
                Ok(text) => Ok(JObject::from(env.new_string(text)?)),
                Err(_) => Ok(JObject::null()),
            }
        })
        .into_outcome();
    match outcome {
        Outcome::Ok(object) => object,
        Outcome::Err(_) | Outcome::Panic(_) => JObject::null(),
    }
}

/// Runs `work` in the native method's frame and returns its bytes as a Java byte array, or null for any refusal.
pub fn answer_bytes<'local>(
    env: &mut EnvUnowned<'local>,
    work: impl FnOnce(&mut Env<'local>) -> Result<Zeroizing<Vec<u8>>, Failure>,
) -> JByteArray<'local> {
    let outcome = env
        .with_env(|env| -> jni::errors::Result<JByteArray<'local>> {
            match work(&mut *env) {
                Ok(bytes) => env.byte_array_from_slice(bytes.as_slice()),
                Err(_) => Ok(JByteArray::null()),
            }
        })
        .into_outcome();
    match outcome {
        Outcome::Ok(array) => array,
        Outcome::Err(_) | Outcome::Panic(_) => JByteArray::null(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vault_path_before_init_is_refused() {
        let layout = Layout {
            vault_dir: "dir".to_string(),
            vault_file: "file".to_string(),
            passkey_record_field: "record".to_string(),
            passkey_rp_id_field: "rp".to_string(),
            passkey_credential_id_field: "credential".to_string(),
            login_password_field: "password".to_string(),
            app_bindings_field: "bindings".to_string(),
        };
        let text = ops::envelope(vault_path(&layout).map(|_| Value::Null));
        assert!(text.contains("not_initialised"), "{text}");
    }
}
