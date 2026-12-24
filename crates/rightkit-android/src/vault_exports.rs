//! The `#[no_mangle]` exports behind the Kotlin object `com.orthiclabs.rightkit.android.vault.NativeVault`.
//!
//! An app invokes [`export_vault_jni!`](crate::export_vault_jni) once, in its own cdylib crate, with the function that
//! returns its [`Layout`](rightkit_vault_provider::Layout):
//!
//! ```ignore
//! rightkit_android::export_vault_jni!(crate::layout::layout);
//! ```
//!
//! Linking: the macro expands the functions inside the app's own crate, so they are `#[no_mangle]` items of the cdylib
//! itself and are exported from it with no re-export or link anchor. The symbols are fixed here as
//! `Java_com_orthiclabs_rightkit_android_vault_NativeVault_<method>`, matching the Kotlin object, whatever the app is
//! called. The macro also re-exports `RightKitNative.nativeInit`, which lives in this rlib. Invoke it exactly once per
//! library.
//!
//! | Method | Needs the root key | Returns | Does |
//! | --- | --- | --- | --- |
//! | `nativeAbiVersion` | no | Int | the ABI version (2) |
//! | `nativeRelyingParty` | no | JSON | the relying party a WebAuthn request names |
//! | `nativeDecideAppBinding` | no | JSON | whether an assetlinks file binds a package and certificate |
//! | `nativeGenerate` | no | JSON | a generated password from options JSON |
//! | `nativeEnrol` | no (password and Secret Key) | ByteArray | the root key, once, for the Keystore to seal |
//! | `nativeListPasskeys` | yes | JSON | the passkeys that may answer a get request |
//! | `nativeCreatePasskey` | yes | JSON | create, store and answer a registration |
//! | `nativeGetAssertion` | yes | JSON | sign an assertion with the chosen passkey |
//! | `nativeListLogins` | yes | JSON | the logins that may be offered to a page or app |
//! | `nativeRevealLogin` | yes | JSON | the one secret read: a login's username and password |
//! | `nativeSaveLogin` | yes | JSON | save a new login |
//! | `nativeFillItems` | yes | JSON | the cards and addresses a chooser may offer, no secret |
//! | `nativeCardFill` | yes | JSON | one card's number and security code, for the verified person |
//! | `nativeAddressFill` | yes | JSON | one address of an item |
//!
//! JSON methods return the provider's envelope (`{"ok":true,...}` or `{"ok":false,"error":...,"detail":...}`) or `null`
//! when the native side itself failed (a JNI error or a panic), which the Kotlin side treats as a refusal. None throws.
//! `nativeEnrol` returns the root key bytes, or `null` for any refusal. Every call that needs the app's files directory
//! answers `not_initialised` (or `null`) before `RightKit.init`.
//!
//! Secrets and zeroing. The root key and the Secret Key arrive as Java values and are copied into zeroizing Rust buffers
//! that are wiped when the call returns. The Java `byte[]` for the root key is the Kotlin side's to wipe; the returned
//! `byte[]` from `nativeEnrol` is the Kotlin side's to seal and then wipe. A Java `String` cannot be wiped at all.

/// The ABI version `nativeAbiVersion` answers. `NativeVault.ABI_VERSION` in Kotlin must equal it.
pub const ABI_VERSION: i32 = 2;

/// What the expansion of [`export_vault_jni!`](crate::export_vault_jni) names. Not for other use.
#[doc(hidden)]
pub mod names {
    pub use super::ABI_VERSION;
    pub use crate::proof::user_verified;
    pub use crate::vault_jni::{
        answer, answer_bytes, answer_secret, key_of, string_of, vault_path,
    };
    pub use jni::objects::{JByteArray, JClass, JObject, JString};
    pub use jni::sys::jint;
    pub use jni::EnvUnowned;
    pub use rightkit_vault_provider::{ops, Layout};
    pub use zeroize::Zeroizing;
}

/// Exports the `NativeVault` JNI functions from the invoking cdylib, over the app's `Layout`. See [`crate::vault_exports`].
#[macro_export]
macro_rules! export_vault_jni {
    ($layout:path) => {
        fn rightkit_vault_layout() -> $crate::vault_exports::names::Layout {
            $layout()
        }

        /// `RightKit.init` looks this up in the app's one library.
        pub use $crate::jni_entry::Java_com_orthiclabs_rightkit_android_RightKitNative_nativeInit;

        mod rightkit_vault_exports {
            use super::rightkit_vault_layout as layout;
            use $crate::vault_exports::names::*;

            /// `fun nativeAbiVersion(): Int`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeAbiVersion<
                'local,
            >(
                _env: EnvUnowned<'local>,
                _class: JClass<'local>,
            ) -> jint {
                ABI_VERSION
            }

            /// `fun nativeRelyingParty(purpose: Int, requestJson: String): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeRelyingParty<
                'local,
            >(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                purpose: jint,
                request_json: JString<'local>,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let request = string_of(env, &request_json)?;
                    ops::relying_party(purpose, &request)
                })
            }

            /// `fun nativeDecideAppBinding(assetLinksJson: String, packageName: String, certSha256Hex: String): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeDecideAppBinding<
                'local,
            >(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                asset_links_json: JString<'local>,
                package_name: JString<'local>,
                cert_sha256_hex: JString<'local>,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let links = string_of(env, &asset_links_json)?;
                    let package = string_of(env, &package_name)?;
                    let cert = string_of(env, &cert_sha256_hex)?;
                    ops::decide_app_binding(&links, &package, &cert)
                })
            }

            /// `fun nativeGenerate(optionsJson: String): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeGenerate<'local>(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                options_json: JString<'local>,
            ) -> JObject<'local> {
                answer_secret(&mut env, |env| {
                    let options = string_of(env, &options_json)?;
                    ops::generate(&options)
                })
            }

            /// `fun nativeEnrol(password: String, secretKey: String): ByteArray?`
            ///
            /// The Account Root Key, once, as 32 bytes, or `null` for any refusal. The Kotlin side seals it under the Keystore key and
            /// then wipes the array.
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeEnrol<'local>(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                password: JString<'local>,
                secret_key: JString<'local>,
            ) -> JByteArray<'local> {
                answer_bytes(&mut env, |env| {
                    let password = Zeroizing::new(string_of(env, &password)?);
                    let secret = Zeroizing::new(string_of(env, &secret_key)?);
                    ops::enrol(&vault_path(&layout())?, &password, &secret)
                })
            }

            /// `fun nativeListPasskeys(rootKey: ByteArray, callerJson: String, requestJson: String): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeListPasskeys<
                'local,
            >(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
                caller_json: JString<'local>,
                request_json: JString<'local>,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    let caller = string_of(env, &caller_json)?;
                    let request = string_of(env, &request_json)?;
                    ops::list_passkeys(&vault_path(&layout())?, &layout(), &key, &caller, &request)
                })
            }

            /// `fun nativeCreatePasskey(rootKey: ByteArray, callerJson: String, requestJson: String, userProof: Int): String?`
            ///
            /// `userProof` must be 1: the person was verified for this very request. Any other value creates nothing.
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeCreatePasskey<
                'local,
            >(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
                caller_json: JString<'local>,
                request_json: JString<'local>,
                user_proof: jint,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    let caller = string_of(env, &caller_json)?;
                    let request = string_of(env, &request_json)?;
                    ops::create_passkey(
                        &vault_path(&layout())?,
                        &layout(),
                        &key,
                        &caller,
                        &request,
                        user_verified(user_proof),
                    )
                })
            }

            /// `fun nativeGetAssertion(rootKey: ByteArray, callerJson: String, requestJson: String, credentialId: String,
            /// userProof: Int): String?`
            ///
            /// `userProof` must be 1: the person was verified for this very request. Any other value signs nothing.
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeGetAssertion<
                'local,
            >(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
                caller_json: JString<'local>,
                request_json: JString<'local>,
                credential_id: JString<'local>,
                user_proof: jint,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    let caller = string_of(env, &caller_json)?;
                    let request = string_of(env, &request_json)?;
                    let credential = string_of(env, &credential_id)?;
                    ops::get_assertion(
                        &vault_path(&layout())?,
                        &layout(),
                        &key,
                        &caller,
                        &request,
                        &credential,
                        user_verified(user_proof),
                    )
                })
            }

            /// `fun nativeListLogins(rootKey: ByteArray, targetJson: String): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeListLogins<
                'local,
            >(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
                target_json: JString<'local>,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    let target = string_of(env, &target_json)?;
                    ops::list_logins(&vault_path(&layout())?, &layout(), &key, &target)
                })
            }

            /// `fun nativeRevealLogin(rootKey: ByteArray, itemId: String, targetJson: String): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeRevealLogin<
                'local,
            >(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
                item_id: JString<'local>,
                target_json: JString<'local>,
            ) -> JObject<'local> {
                answer_secret(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    let item = string_of(env, &item_id)?;
                    let target = string_of(env, &target_json)?;
                    ops::reveal_login(&vault_path(&layout())?, &layout(), &key, &item, &target)
                })
            }

            /// `fun nativeSaveLogin(rootKey: ByteArray, targetJson: String, title: String, username: String, password: String):
            /// String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeSaveLogin<'local>(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
                target_json: JString<'local>,
                title: JString<'local>,
                username: JString<'local>,
                password: JString<'local>,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    let target = string_of(env, &target_json)?;
                    let title = string_of(env, &title)?;
                    let username = string_of(env, &username)?;
                    let password = Zeroizing::new(string_of(env, &password)?);
                    ops::save_login(
                        &vault_path(&layout())?,
                        &layout(),
                        &key,
                        &target,
                        &title,
                        &username,
                        &password,
                    )
                })
            }

            /// `fun nativeFillItems(rootKey: ByteArray): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeFillItems<'local>(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    ops::fill_items(&vault_path(&layout())?, &layout(), &key)
                })
            }

            /// `fun nativeCardFill(rootKey: ByteArray, recordId: String): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeCardFill<'local>(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
                record_id: JString<'local>,
            ) -> JObject<'local> {
                answer_secret(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    let record = string_of(env, &record_id)?;
                    ops::card_fill(&vault_path(&layout())?, &layout(), &key, &record)
                })
            }

            /// `fun nativeAddressFill(rootKey: ByteArray, recordId: String, addressId: String): String?`
            #[no_mangle]
            pub extern "system" fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_nativeAddressFill<
                'local,
            >(
                mut env: EnvUnowned<'local>,
                _class: JClass<'local>,
                root_key: JByteArray<'local>,
                record_id: JString<'local>,
                address_id: JString<'local>,
            ) -> JObject<'local> {
                answer(&mut env, |env| {
                    let key = key_of(env, &root_key)?;
                    let record = string_of(env, &record_id)?;
                    let address = string_of(env, &address_id)?;
                    ops::address_fill(&vault_path(&layout())?, &layout(), &key, &record, &address)
                })
            }
        }
    };
}

#[cfg(test)]
mod tests {
    /// Type-checks the expansion here, so it does not wait for an app build.
    mod expansion {
        fn layout() -> rightkit_vault_provider::Layout {
            rightkit_vault_provider::Layout {
                vault_dir: "dir".to_string(),
                vault_file: "file".to_string(),
                passkey_record_field: "record".to_string(),
                passkey_rp_id_field: "rp".to_string(),
                passkey_credential_id_field: "credential".to_string(),
                login_password_field: "password".to_string(),
                app_bindings_field: "bindings".to_string(),
            }
        }

        crate::export_vault_jni!(layout);
    }

    #[test]
    fn the_vault_expansion_reexports_the_shared_android_initializer() {
        let exported =
            expansion::Java_com_orthiclabs_rightkit_android_RightKitNative_nativeInit as *const ();
        let original =
            crate::jni_entry::Java_com_orthiclabs_rightkit_android_RightKitNative_nativeInit
                as *const ();
        assert_eq!(exported, original);
    }

    const EXPORTS: &str = include_str!("vault_exports.rs");
    const KOTLIN: &str = include_str!(
        "../android/src/main/kotlin/com/orthiclabs/rightkit/android/vault/NativeVault.kt"
    );

    /// The parameter types between the parentheses of a declaration, one per `name: Type`.
    fn types(declaration: &str) -> Vec<&str> {
        let open = declaration.find('(').map_or(declaration.len(), |at| at + 1);
        let close = declaration.find(')').unwrap_or(declaration.len());
        declaration
            .get(open..close)
            .unwrap_or_default()
            .split(',')
            .filter_map(|parameter| parameter.split_once(':'))
            .map(|(_, kind)| kind.trim())
            .collect()
    }

    fn java_type(kind: &str) -> &str {
        match kind.split('<').next().unwrap_or_default() {
            "JString" => "String",
            "JByteArray" => "ByteArray",
            "jint" => "Int",
            other => other,
        }
    }

    // A wrong name fails to link only when called, and a wrong order is not caught at all.
    #[test]
    fn every_kotlin_declaration_has_an_export_with_the_same_parameters() {
        let mut declared = 0;
        for declaration in KOTLIN.split("external fun ").skip(1) {
            let name = declaration.split('(').next().unwrap_or_default();
            let symbol =
                format!("fn Java_com_orthiclabs_rightkit_android_vault_NativeVault_{name}<");
            let export = EXPORTS.split(&symbol).nth(1);
            assert!(export.is_some(), "no export for {name}");
            let rust: Vec<&str> = types(export.unwrap_or_default())
                .into_iter()
                .skip(2) // the env and the class
                .map(java_type)
                .collect();
            assert_eq!(types(declaration), rust, "{name}");
            declared += 1;
        }
        assert_eq!(declared, 11);
    }

    #[test]
    fn both_sides_state_the_same_abi_version() {
        let kotlin = format!("const val ABI_VERSION: Int = {}\n", super::ABI_VERSION);
        assert!(KOTLIN.contains(&kotlin), "{kotlin}");
    }
}
