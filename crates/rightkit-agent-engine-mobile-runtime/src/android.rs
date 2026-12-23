//! JNI surface of the mobile runtime for an Android app (CodeRight AND-3), beside the C ABI of
//! [`crate::ffi`].
//!
//! Every method forwards one to one to the Rust function of the same name in [`crate::ffi`], so
//! the portable behaviour is fixed once there and this file holds only marshalling: a Java
//! `String` in, a Java `String` out, the runtime handle as a `long`. Everything crosses as UTF-8
//! JSON exactly as it does for the iPhone. Nothing here is process-backed: the runtime is the
//! in-process engine host, and the git, journal and capability entry points of the C ABI stay
//! reachable through the same shared functions.
//!
//! The Kotlin side is `com.orthiclabs.rightkit.android.RightKitMobileRuntime`, a `object` whose
//! methods are `@JvmStatic external fun` with the names and signatures given on each function
//! below. The application `Context`, app paths and Keystore are captured once by
//! `rightkit-android` (`RightKitNative.nativeInit`); call that first, then name the host to
//! `rightkit_agent_config` and set the options of [`crate::host_options`], as the start-up
//! contract of [`crate::ffi`] says.
//!
//! # Switch
//! Compiled only for `target_os = "android"` with the crate feature `android` (which brings in
//! `jni`). With the feature off, which is the default, none of this exists.
//!
//! # Linking
//! An app's cdylib that depends on this crate must re-export this module (`pub use
//! rightkit_agent_engine_mobile_runtime::android::*;`) or call [`link_anchor`] so the linker
//! keeps the `Java_*` symbols.
//!
//! # Errors
//! A failure that has no result value (a bad string argument, a runtime that could not be built)
//! throws a `RuntimeException` and returns the default. A turn that fails still returns `-1`, with
//! the reason from `nativeLastError`, as in the C ABI. A panic never unwinds into the JVM.
//!
//! UNVERIFIED on a device: written against the `jni` 0.22 types that `rightkit-android` uses.

#![cfg(all(feature = "android", target_os = "android"))]

pub mod host;

use crate::ffi::{self, RuntimeHandle};
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JClass, JString, Reference};
use jni::sys::{jboolean, jint, jlong};
use jni::{Env, EnvUnowned};
use std::ffi::{c_char, CStr, CString};

/// A failure that becomes a Java `RuntimeException`.
#[derive(Debug)]
struct NativeError(String);

impl std::fmt::Display for NativeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NativeError {}

impl From<jni::errors::Error> for NativeError {
    fn from(error: jni::errors::Error) -> Self {
        Self(error.to_string())
    }
}

/// Run `body` with the `Env`, turning an error or a panic into a thrown `RuntimeException` and
/// the type's default value.
macro_rules! native {
    ($env:ident, |$e:ident| $body:expr) => {
        $env.with_env(|$e| -> std::result::Result<_, NativeError> { $body })
            .resolve::<ThrowRuntimeExAndDefault>()
    };
}

/// A Java string as a NUL-terminated C string. Fails on a null string or an interior NUL.
fn c_string(env: &Env<'_>, value: &JString<'_>) -> Result<CString, NativeError> {
    if value.is_null() {
        return Err(NativeError("string argument is null".into()));
    }
    let text = value.try_to_string(env)?;
    CString::new(text).map_err(|_| NativeError("string argument contains a NUL".into()))
}

/// Copy a string the C ABI returned and release it. `None` for a null pointer.
fn take_string(pointer: *mut c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    // SAFETY: `pointer` came from a `ffi` function, which returns a NUL-terminated string that the
    // caller owns and releases with `string_free`, once, here.
    let text = unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned();
    unsafe { ffi::string_free(pointer) };
    Some(text)
}

/// A returned C string as a Java string; null in, null out.
fn java_string<'local>(
    env: &mut Env<'local>,
    pointer: *mut c_char,
) -> Result<JString<'local>, NativeError> {
    match take_string(pointer) {
        Some(text) => Ok(env.new_string(text)?),
        None => Ok(JString::default()),
    }
}

fn handle(raw: jlong) -> *mut RuntimeHandle {
    raw as usize as *mut RuntimeHandle
}

/// `external fun nativeNew(configJson: String): Long`. The handle, never 0; throws with the reason
/// when the runtime could not be built. Release it once with `nativeFree`.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeNew<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    config_json: JString<'local>,
) -> jlong {
    native!(env, |env| {
        let config = c_string(env, &config_json)?;
        let mut error: *mut c_char = std::ptr::null_mut();
        // SAFETY: `config` is a live NUL-terminated string and `error` a writable out-pointer.
        let created = unsafe { ffi::runtime_new(config.as_ptr(), &mut error) };
        if created.is_null() {
            let reason = take_string(error).unwrap_or_else(|| "runtime was not built".into());
            return Err(NativeError(reason));
        }
        Ok(created as usize as jlong)
    })
}

/// `external fun nativeFree(handle: Long)`. Once per handle, with no call in flight on it.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeFree<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
) {
    native!(env, |_env| {
        // SAFETY: the Kotlin owner passes a handle from `nativeNew` that it has not freed.
        unsafe { ffi::runtime_free(handle(runtime)) };
        Ok(())
    })
}

/// `external fun nativeSubmit(handle: Long, text: String): Int`. Runs one turn to completion:
/// 0 on success, -1 on failure (see `nativeLastError`). Blocks, so call it off the main thread.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeSubmit<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
    text: JString<'local>,
) -> jint {
    native!(env, |env| {
        let text = c_string(env, &text)?;
        // SAFETY: a live handle and a NUL-terminated string.
        Ok(unsafe { ffi::runtime_submit(handle(runtime), text.as_ptr()) })
    })
}

/// `external fun nativeInterrupt(handle: Long)`. Stops the running turn (the phone's "stop").
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeInterrupt<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
) {
    native!(env, |_env| {
        // SAFETY: a live handle.
        unsafe { ffi::runtime_interrupt(handle(runtime)) };
        Ok(())
    })
}

/// `external fun nativeDrainEvents(handle: Long): String?`. A JSON array of the events the host
/// has not seen; safe to call while `nativeSubmit` runs on another thread.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeDrainEvents<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
) -> JString<'local> {
    native!(env, |env| {
        // SAFETY: a live handle.
        java_string(env, unsafe { ffi::runtime_drain_events(handle(runtime)) })
    })
}

/// `external fun nativeCursor(handle: Long): Long`. Sequence of the last event handed to the host.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeCursor<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
) -> jlong {
    native!(env, |_env| {
        // SAFETY: a live handle.
        Ok(unsafe { ffi::runtime_cursor(handle(runtime)) })
    })
}

/// `external fun nativeSetCursor(handle: Long, cursor: Long)`.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeSetCursor<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
    cursor: jlong,
) {
    native!(env, |_env| {
        // SAFETY: a live handle.
        unsafe { ffi::runtime_set_cursor(handle(runtime), cursor) };
        Ok(())
    })
}

/// `external fun nativeCheckpoint(handle: Long): String?`. The durable checkpoint (transcript and
/// event sequence, no credentials); null on failure.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeCheckpoint<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
) -> JString<'local> {
    native!(env, |env| {
        // SAFETY: a live handle.
        java_string(env, unsafe { ffi::runtime_checkpoint(handle(runtime)) })
    })
}

/// `external fun nativeLastError(handle: Long): String?`. The reason of the last failed call, or
/// null.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeLastError<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
) -> JString<'local> {
    native!(env, |env| {
        // SAFETY: a live handle.
        java_string(env, unsafe { ffi::runtime_last_error(handle(runtime)) })
    })
}

/// `external fun nativeToolNames(handle: Long): String?`. A JSON array of tool names.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeToolNames<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
) -> JString<'local> {
    native!(env, |env| {
        // SAFETY: a live handle.
        java_string(env, unsafe { ffi::runtime_tool_names(handle(runtime)) })
    })
}

/// `external fun nativePendingApprovals(handle: Long): String?`. A JSON array of the tool-call
/// ids blocked on the user.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativePendingApprovals<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
) -> JString<'local> {
    native!(env, |env| {
        // SAFETY: a live handle.
        java_string(env, unsafe {
            ffi::runtime_pending_approvals(handle(runtime))
        })
    })
}

/// `external fun nativeResolveApproval(handle: Long, toolCallId: String, approved: Boolean): Int`.
/// 1 when a waiter was released, 0 when nothing waited under that id.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeResolveApproval<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
    tool_call_id: JString<'local>,
    approved: jboolean,
) -> jint {
    native!(env, |env| {
        let id = c_string(env, &tool_call_id)?;
        // SAFETY: a live handle and a NUL-terminated string.
        Ok(unsafe { ffi::runtime_resolve_approval(handle(runtime), id.as_ptr(), approved) })
    })
}

/// `external fun nativeResolveQuestion(handle: Long, questionId: String, answersJson: String):
/// Int`. 1 released, 0 nothing waiting, -1 the answers were not valid.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeResolveQuestion<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
    question_id: JString<'local>,
    answers_json: JString<'local>,
) -> jint {
    native!(env, |env| {
        let id = c_string(env, &question_id)?;
        let answers = c_string(env, &answers_json)?;
        // SAFETY: a live handle and two NUL-terminated strings.
        Ok(
            unsafe {
                ffi::runtime_resolve_question(handle(runtime), id.as_ptr(), answers.as_ptr())
            },
        )
    })
}

/// `external fun nativeResolvePlan(handle: Long, planId: String, approved: Boolean): Int`.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeResolvePlan<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    runtime: jlong,
    plan_id: JString<'local>,
    approved: jboolean,
) -> jint {
    native!(env, |env| {
        let id = c_string(env, &plan_id)?;
        // SAFETY: a live handle and a NUL-terminated string.
        Ok(unsafe { ffi::runtime_resolve_plan(handle(runtime), id.as_ptr(), approved) })
    })
}

/// `external fun nativeGitExecute(requestJson: String): String`. A typed workspace Git operation;
/// the reply is always `{ok,value}` or `{ok:false,error}` and excludes credentials.
#[no_mangle]
pub extern "system" fn Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeGitExecute<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    request_json: JString<'local>,
) -> JString<'local> {
    native!(env, |env| {
        let request = c_string(env, &request_json)?;
        // SAFETY: a NUL-terminated string.
        java_string(env, unsafe { ffi::git_execute(request.as_ptr()) })
    })
}

/// References the entry points so a dependent cdylib keeps the symbols. Call it once from the app
/// crate, or `pub use` this module instead.
#[doc(hidden)]
pub fn link_anchor() -> usize {
    Java_com_orthiclabs_rightkit_android_RightKitMobileRuntime_nativeNew as *const () as usize
}
