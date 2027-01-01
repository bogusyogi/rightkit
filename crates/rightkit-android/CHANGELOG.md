# Changelog

## 0.5.0 (unreleased)

- **Breaking:** the feature `vault-jni` is gone with its modules (`account`, `launcher`, `phone`, `screen`, `sync_flow`, `vault_exports`, `vault_jni`). They worked on Ward's vault and are in Ward's crate `ward-vault-jni`. The Kotlin module, its classes and `NativeVault.kt` are unchanged.

## 0.4.1

- Built on `rightkit-vault-provider` 0.2.0. No change of its own.

## 0.4.0

- `nativeAccountSignIn` pairs with an invitation (`join_begin`, `join_step`, `join_close`) and begins and finishes the Cloudflare sign-in (`cf_begin`, `cf_finish`).
- `recover_bind_email` signs in with the recovered account's own proof.
Built for both ABIs and unit-tested on Linux (Rust and JVM); not run on a device or emulator.

- **Breaking.** The vault ABI is 3. `nativeEnrol` is gone; new `nativeLauncher`, `nativeLauncherSubmit`, `nativeLauncherOpen` and `nativeLauncherEnrol`. `UnlockController`, `UnlockHost` and the `items` package are gone: the launcher screen's state and search are now Rust (`launcher`), and Kotlin has `LauncherDriver`, `LauncherView` and `LauncherHost`. `VaultLauncherActivity` exposes `driver`, not `controller`.
- New `phone` and `account` (with `vault-jni`): signs up or in through `rightkit-account-client`'s client, creates the vault under the account id (file format 3) with an `RPR1-` recovery code, keeps the code sealed under the root key until the person confirms it, and opens it with the master password.
- `DeviceUnlockConfig.allowDeviceCredential`: the screen lock PIN, pattern or password unlocks too. On Android 9 and 10 the key is then time-bound (10 s). An app that turns it on changes its key alias.
- `VaultLauncherActivity.openProviderSettings` and `openAutofillSettings`.
- Fixed: a minified release build failed on JNA's `java.awt` references.

## 0.3.11

- Fixed, **not compiled or tested**: `mesh.ChatThread` keeps text typed while a message is being sent.
- Fixed, **not compiled or tested**: `ChatThreadSendTest` used `ChatHarness.entries`, which a data class does not have, so the mesh tests could not compile.

## 0.3.10
- Added, not compiled (bogusyogi/rightkit#2960): `mesh.ChatHarness.displayName`, `SendReceipt.displayName`, `ChatsEmptyReason` with `MeshState.chatsEmptyReason`, and `PairingInput.code`. `MeshModel.pair` ignores a blank code.

- Fix: two live screens asking for one permission shared a registry key, so the later one took the earlier one's answer. `PermissionRequest.register` takes a `caller` that names the screen. Not compiled.
- Added, not compiled (bogusyogi/rightkit#2960): `applock.AppLockController.follow(activity)` locks on stop and asks once for each lock; `mesh.ChatThreadState.status(receiptWords)` and `statusIsError`; new `permission.PermissionRequest` with `PermissionState`, one runtime permission with its refusal. Moved out of an app; the words and views stay there. The gate now also runs the unit tests with `-Prightkit.mesh=true`.
- `dictation`: new `Context.hasRecordPermission`, `Context.copyPlainText`, `DictationController.requestRecordFrom(intent, extra)` and `DictationController.follow(owner)`, moved out of HeardRight; the extra name and clip label come from the app. Not compiled or run yet.
- Fixed: the autofill and Credential Manager activities now keep their windows out of screenshots, screen recordings and the recents thumbnail. A dialog has its own window: show it with the new `unlock.ScreenProtection.show`.
- `unlock.SecretFields.harden` sets the password input type after single line, so the field stays masked.
- New `vault.NativeVaultEngine` and, with `vault-jni`, `export_vault_jni!(layout)`: the vault's JNI surface and its exports, under `com.orthiclabs.rightkit.android.vault.NativeVault`. New `provider.VaultBinding` and `VaultBound`, so an app says its configuration once; the members it defaults are now `open` instead of `abstract`. New `RightKitApplication`, and an opt-in `launcher` package (`-Prightkit.launcher=true`, adds `androidx.appcompat` 1.7.0) with `VaultLauncherActivity`. Moved out of the app; names, views and wording come from the app. Not compiled or run yet.

## 0.3.9
- `android-agent-client`: the live answer did not appear while it was being written, and a stored event could be lost after it. `TranscriptReducer` now reads the event kind from `$kind`, as the daemon sends it, and live events no longer move the cursor. Not compiled.
- `mesh`: new `MeshChatClient` (with `MeshChatConfiguration` and `MeshChatWording`), the `MeshClient` over `MeshLink` and `MeshPhoneClient`; `ChatThread`, `PairingNumber`, `MeshModel.openLink`, `MeshState.chatsOn` and `chat`, and `MeshDevice.appVersion`. `applock`: new `AppLockController`. Moved out of the app; names, keys and wording come from the app. Not compiled or run yet.
- `mesh`: new `MeshModel`, `MeshState`, `MeshClient` and the chat types (`ChatPeer`, `ChatSummary`, `ChatMessage`, `ChatHarness`, `PeerPlatform`, `SendReceipt`, `PairingStep`, `ChatException`), moved out of the app; wording comes from the app. Adds `lifecycle-viewmodel-ktx` 2.8.7. `qr`: new `QrCamera`; adds `camera-view`, `camera-lifecycle` and `camera-camera2` 1.4.2. Not compiled or run yet.
- `android-agent-client`: plain Kotlin state holders for the host's screens, moved out of the app (`StateHolder`, `SessionModel`, `SessionListModel`, `PairingModel`, `AgentNavigation`, `loadNativeLibrary`, `SessionSummary.details` and `TranscriptRow.awaitsDecision`); wording comes from the app. Not compiled or run yet.
- New public `KeystoreStringVault`: one string in `SharedPreferences`, sealed by an `AndroidKeyStore` AES-256-GCM key; the host names the file, alias and keys. It shares key creation with `RightKitKeystore`. Not compiled or run yet.

- New Gradle module `android-agent-client` (`com.orthiclabs.rightkit.android.agent`, no third-party runtime dependency): `DaemonClient`, `DaemonConfig`, `TranscriptReducer`, `loadSessionListing`, `followTranscript`, `OfflineCache`, `PairingStore` and `OnDeviceRuntime` over a host `NativeRuntime`; storage names and wording come from the app. Not compiled or run yet.
- Follows `rightkit-models` 0.7.10.
- Fixed: `DictationController.onStop` while the model loads cancels that recording; the microphone opened once loading ended.
- `dictation`: `DictationController` now owns the microphone permission gate, launch record requests, resume/stop rules and the self-ended capture stop, and ignores a second tap while the model loads; `ProcessDictationEngine` and `pcmCapture` are new. Not compiled or run yet.
- New Kotlin: `autofill.LoginAutofillService`, `LoginAutofillAuthActivity` and `ConfirmSaveLoginActivity`; `unlock.VerifiedActivity` and `PromptFailure`; `provider.VaultEngine`, `PasskeyCeremony`, `RevealedLogin`, `CredentialEntryIds` and `PrivilegedAllowlist`; `NativeCall.linked`, `guarded` and `abiMatches`; `CallerPreparation.decideFromAnswers`; `AutofillRules.loginLabel`. `OperationThreads.background` and `foreground` are public.
- New opt-in `credentials` package (`-Prightkit.credentials=true`, adds `androidx.credentials` 1.5.0): the provider service and its create, get and unlock activities.
- New `android/release-gates.gradle.kts`: no accessibility service, no placeholder allowlist.
- New Rust: `proof` (the one `userProof` that signs, 1) and, with the `vault-jni` feature, `vault_jni`.
- New Kotlin `dictation` package: `PcmRecorder`, `DictationEngine`, `DictationEngineHolder` and `DictationController`; wording comes from the app. Not compiled or run yet.
- New Kotlin: `autofill.FillController` and `AutofillRules`, `provider.CallerFacts`, `provider.CredentialListing` and `provider.NativeCall`, and `unlock.VerifiedRunner`. The root key is wiped on every exit, including a rejected worker, a finishing activity and a listing that throws.

## 0.3.8

- Requires `rightkit-models` =0.7.9, which gives EmbeddingGemma 2 Q4 a download address.
- New Kotlin packages for a credential provider, with every name and wording supplied by the app: `autofill` (form parsing, a take-once pending save), `items` (index and search), `provider` (asset links, caller preparation) and `unlock` (a biometric Keystore key around a root key, and the lock controller).

## 0.3.7

Requires `rightkit-models` =0.7.8, which adds the public Membrane runtime download and the shared-runtime install (feature `rightapps`, not enabled here). Nothing here changes; the exact pin moves so the workspace resolves. Not compiled for Android here.

## 0.3.6

Requires `rightkit-models` =0.7.7, which adds RK-D23's verified-install records. Nothing here changes; the exact pin moves so the workspace resolves. Not compiled for Android here.

## 0.3.5

- The optional `models` feature pins `rightkit-models` `=0.7.6` (additive memory snapshot in that release). No code change.

## 0.3.4

- The optional `models` feature pins `rightkit-models` `=0.7.4` (the Windows Whisper archive digest moved to the stored archive). No code change.

## 0.3.3

- The optional `models` bridge requires `rightkit-models` =0.7.3 (the release that uses `rightkit-roots` 0.3.0). No code change.

## 0.3.2 (unpublished candidate)

- Optional `models` UniFFI bridge delegates authenticated pinned model delivery, bounded extraction, replacement and recovery to rightkit-models 0.7.2. Host supplies catalogue and pins.
- Optional Gradle model state wrapper with cooperative cancellation, handle cleanup and visible recovery failures; disabled consumers exclude its sources.
- Android scripts select models explicitly, work from packaged crate manifests and generate Kotlin for the selected native library. No Maven publication introduced.

## 0.3.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- Added `android/sample/` (rightkit#209): the Auto Backup and device-transfer exclusion of `files/rightkit-credentials/` as `res/xml/rightkit_backup_rules.xml`, `res/xml/rightkit_data_extraction_rules.xml` and a manifest fragment wiring both. Not part of the library AAR.

## 0.3.0 — unpublished staging

- BREAKING (D23): public signatures take `rightkit-credentials` 0.4 types (`Store`, `Secret` or the Android keystore bridge), which changes their type identity from 0.2. Requires rightkit-credentials 0.4.0 (unpublished staging).

## 0.2.0 (2026-10-17)

- Added (rightkit#156, bounded piece): `crash` module. `install_panic_recorder(dir)` chains a panic hook that writes one report per panic (bridge version, time, thread, source location; never the panic message), keeps the newest 8, and `pending_reports`, `read_report` (name-validated, size-bounded) and `clear_reports` serve the next launch. `AppPaths::crash_dir()` is `<files_dir>/crashes`. Still deferred: native signal crash capture and the Java `UncaughtExceptionHandler`, and AAudio capture (needs `libaaudio` linking and a device pass). Not compiled or run here.

## 0.2.0

- `jni` 0.21.1 to 0.22.4, together with `rustls-platform-verifier` 0.7.x (its `platform-verifier` feature; 0.7 depends on `jni` 0.22, so the `Env` and `JObject` handed to `init_with_env` are the verifier's own types). Exported JNI symbol names and signatures are unchanged: `Java_com_orthiclabs_rightkit_android_RightKitNative_nativeInit` takes `(EnvUnowned, JClass, JObject, JString, JString, JString, jboolean)`, the same native signature as before, and the Kotlin side and the `RightKitKeystore` contract did not change.
- Breaking (Rust API): `ContextHandle::with_env_dyn` and `ContextHandleExt::with_env` take `&mut jni::Env<'_>` instead of `&mut JNIEnv<'_>`; `AndroidContext::application_context` returns `&Global<JObject<'static>>` instead of `&GlobalRef`; `jni_entry::initialise` and `init_platform_verifier` take `&mut jni::Env<'_>`. `jni_error_code` also maps `Error::CaughtJavaException` to `JNI_EXCEPTION`.
- Behaviour kept: `with_env` attaches through `JavaVM::attach_current_thread` (permanent attach, one local frame per call), clears a pending exception when the closure fails and reports it as `AndroidError::Jni`. The Keystore bridge still reads only `RightKitBridgeException.getCode()` and never the message.
- Still unverified: not compiled or run here; needs the first CI build and an emulator pass.

## 0.1.0

- New crate (rightkit#149, rightkit#148). UniFFI 0.29 proc-macro surface (`bridge_version`, `is_initialised`, `app_dirs`, `supported_abis`, `min_sdk`, `log_debug`; records `AppDirs`, enum `LogLevel`, error `AndroidError`), JNI init (`RightKitNative.nativeInit`: captures the `JavaVM`, application `Context` and app paths once), the `ContextHandle` / `ContextHandleExt` / `StaticContext` handle for crates above this one, the JNI `KeystoreBridge` installed into `rightkit-credentials` at init, a debug-only logcat sink, an optional `platform-verifier` feature, the Gradle library module under `android/` (Kotlin `RightKit.init`, `RightKitKeystore`, packaging of `jniLibs/<abi>` and generated bindings, ABIs `arm64-v8a` and `x86_64`, minSdk 28), and the toolchain bootstrap and build scripts with a pins file.
- Unverified: nothing here has been compiled, tested, run on a device or emulator, or built with Gradle. The pure parts (paths, ABI table, pin file drift, logcat formatting, error and code mapping) have host unit tests that have not been run yet.
