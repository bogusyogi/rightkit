//! The JNI surface bound to a class the host names, registered with `RegisterNatives` from the
//! host's `JNI_OnLoad` ([`crate::export_android_natives`]).
//!
//! The Java class declares these `external fun` methods, each forwarding to the function of
//! [`crate::ffi`] of the same name in snake case:
//!
//! * `(requestJson: String): String?`: `gitExecute`, `dispatchCapability`,
//!   `dispatchCapabilitiesWithResources`, `auditLogRead`, `branchCreate`, `branchList`,
//!   `branchAbandon`, `conversationFork`, `cloudProvisionWorkspace`, `cloudStartRun`,
//!   `cloudResumeEventsSince`, `memoryList`, `memoryWrite`, `memoryDelete`, `skillsCatalogList`,
//!   `skillsCatalogSearch`. A null or unreadable request answers null.
//! * `runtimeNew(configJson: String): String`: `{"handle":<n>}` or `{"error":"<text>"}`, so no
//!   failure hides behind a zero handle.
//! * `runtimeFree(handle: Long)`, `runtimeInterrupt(handle: Long)`
//! * `runtimeSubmit(handle: Long, text: String): Int`
//! * `runtimeDrainEvents(handle: Long)`, `runtimePendingApprovals(handle: Long)`,
//!   `runtimeLastError(handle: Long)`, each `String?`
//! * `runtimeResolveApproval(handle: Long, toolCallId: String, approved: Boolean): Int`
//! * `runtimeResolveQuestion(handle: Long, questionId: String, answersJson: String): Int`
//! * `runtimeResolvePlan(handle: Long, planId: String, approved: Boolean): Int`
//!
//! A status method answers -1 for a string argument that cannot be read.

use super::{c_string, handle, take_string};
use crate::ffi;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JObject, JString};
use jni::strings::{JNIStr, JNIString};
use jni::sys::{jboolean, jint, jlong};
use jni::{jni_str, Env, EnvUnowned, JavaVM, NativeMethod};
use std::ffi::{c_char, c_void};

/// The raw Java VM pointer `JNI_OnLoad` receives.
pub type RawJavaVm = jni::sys::JavaVM;

/// Defines the host library's `JNI_OnLoad`: it runs `setup` (name the host and set the options of
/// [`crate::host_options`]), then binds the methods of `android::host` to `class`, a name such as
/// `"com/example/NativeEngine"`.
#[macro_export]
macro_rules! export_android_natives {
    ($class:expr, $setup:path) => {
        /// Sets the host up and registers the native methods when the library is loaded.
        ///
        /// # Safety
        /// Only the Java VM calls this, with its own VM pointer.
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn JNI_OnLoad(
            vm: *mut $crate::android::host::RawJavaVm,
            _reserved: *mut ::std::ffi::c_void,
        ) -> i32 {
            $setup();
            // SAFETY: `vm` is the pointer the Java VM passed to this call.
            unsafe { $crate::android::host::register(vm, $class) }
        }
    };
}

/// Binds the methods to `class`. Returns the JNI version for `JNI_OnLoad`, or `JNI_ERR` when the
/// class or one of its methods is missing, which fails the library load.
///
/// # Safety
/// `vm` is the valid Java VM pointer of this process.
pub unsafe fn register(vm: *mut RawJavaVm, class: &str) -> jint {
    // SAFETY: the caller passes the Java VM's own pointer.
    let vm = unsafe { JavaVM::from_raw(vm) };
    let registered = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        // SAFETY: every entry of `methods` pairs a function with its own signature.
        unsafe { env.register_native_methods(JNIString::from(class), &methods()) }
    });
    match registered {
        Ok(()) => jni::sys::JNI_VERSION_1_6,
        Err(_) => jni::sys::JNI_ERR,
    }
}

fn method(
    name: &'static JNIStr,
    signature: &'static JNIStr,
    pointer: *mut c_void,
) -> NativeMethod<'static> {
    // SAFETY: used only by `methods`, which pairs each function with its own signature.
    unsafe { NativeMethod::from_raw_parts(name, signature, pointer) }
}

fn methods() -> [NativeMethod<'static>; 26] {
    let json = jni_str!("(Ljava/lang/String;)Ljava/lang/String;");
    let text_of_handle = jni_str!("(J)Ljava/lang/String;");
    let of_handle = jni_str!("(J)V");
    let decision = jni_str!("(JLjava/lang/String;Z)I");
    [
        method(jni_str!("gitExecute"), json, git_execute as *mut c_void),
        method(
            jni_str!("dispatchCapability"),
            json,
            dispatch_capability as *mut c_void,
        ),
        method(
            jni_str!("dispatchCapabilitiesWithResources"),
            json,
            dispatch_capabilities_with_resources as *mut c_void,
        ),
        method(
            jni_str!("auditLogRead"),
            json,
            audit_log_read as *mut c_void,
        ),
        method(jni_str!("branchCreate"), json, branch_create as *mut c_void),
        method(jni_str!("branchList"), json, branch_list as *mut c_void),
        method(
            jni_str!("branchAbandon"),
            json,
            branch_abandon as *mut c_void,
        ),
        method(
            jni_str!("conversationFork"),
            json,
            conversation_fork as *mut c_void,
        ),
        method(
            jni_str!("cloudProvisionWorkspace"),
            json,
            cloud_provision_workspace as *mut c_void,
        ),
        method(
            jni_str!("cloudStartRun"),
            json,
            cloud_start_run as *mut c_void,
        ),
        method(
            jni_str!("cloudResumeEventsSince"),
            json,
            cloud_resume_events_since as *mut c_void,
        ),
        method(jni_str!("memoryList"), json, memory_list as *mut c_void),
        method(jni_str!("memoryWrite"), json, memory_write as *mut c_void),
        method(jni_str!("memoryDelete"), json, memory_delete as *mut c_void),
        method(
            jni_str!("skillsCatalogList"),
            json,
            skills_catalog_list as *mut c_void,
        ),
        method(
            jni_str!("skillsCatalogSearch"),
            json,
            skills_catalog_search as *mut c_void,
        ),
        method(jni_str!("runtimeNew"), json, runtime_new as *mut c_void),
        method(
            jni_str!("runtimeFree"),
            of_handle,
            runtime_free as *mut c_void,
        ),
        method(
            jni_str!("runtimeSubmit"),
            jni_str!("(JLjava/lang/String;)I"),
            runtime_submit as *mut c_void,
        ),
        method(
            jni_str!("runtimeInterrupt"),
            of_handle,
            runtime_interrupt as *mut c_void,
        ),
        method(
            jni_str!("runtimeDrainEvents"),
            text_of_handle,
            runtime_drain_events as *mut c_void,
        ),
        method(
            jni_str!("runtimePendingApprovals"),
            text_of_handle,
            runtime_pending_approvals as *mut c_void,
        ),
        method(
            jni_str!("runtimeResolveApproval"),
            decision,
            runtime_resolve_approval as *mut c_void,
        ),
        method(
            jni_str!("runtimeResolveQuestion"),
            jni_str!("(JLjava/lang/String;Ljava/lang/String;)I"),
            runtime_resolve_question as *mut c_void,
        ),
        method(
            jni_str!("runtimeResolvePlan"),
            decision,
            runtime_resolve_plan as *mut c_void,
        ),
        method(
            jni_str!("runtimeLastError"),
            text_of_handle,
            runtime_last_error as *mut c_void,
        ),
    ]
}

fn to_jstring<'local>(env: &mut Env<'local>, text: Option<String>) -> JString<'local> {
    text.and_then(|value| env.new_string(value).ok())
        .unwrap_or_default()
}

macro_rules! json_methods {
    ($($name:ident => $call:ident;)*) => {$(
        extern "system" fn $name<'local>(
            mut env: EnvUnowned<'local>,
            _this: JObject<'local>,
            request: JString<'local>,
        ) -> JString<'local> {
            env.with_env(|env| -> jni::errors::Result<JString<'local>> {
                let Ok(request) = c_string(env, &request) else {
                    return Ok(JString::default());
                };
                // SAFETY: a NUL-terminated string that outlives the call.
                let response = take_string(unsafe { ffi::$call(request.as_ptr()) });
                Ok(to_jstring(env, response))
            })
            .resolve::<ThrowRuntimeExAndDefault>()
        }
    )*};
}

json_methods! {
    git_execute => git_execute;
    dispatch_capability => runtime_dispatch_capability;
    dispatch_capabilities_with_resources => runtime_dispatch_capabilities_with_resources;
    audit_log_read => audit_log_read;
    branch_create => branch_create;
    branch_list => branch_list;
    branch_abandon => branch_abandon;
    conversation_fork => conversation_fork;
    cloud_provision_workspace => cloud_provision_workspace;
    cloud_start_run => cloud_start_run;
    cloud_resume_events_since => cloud_resume_events_since;
    memory_list => memory_list;
    memory_write => memory_write;
    memory_delete => memory_delete;
    skills_catalog_list => skills_catalog_list;
    skills_catalog_search => skills_catalog_search;
}

extern "system" fn runtime_new<'local>(
    mut env: EnvUnowned<'local>,
    _this: JObject<'local>,
    config: JString<'local>,
) -> JString<'local> {
    env.with_env(|env| -> jni::errors::Result<JString<'local>> {
        let Ok(config) = c_string(env, &config) else {
            let reply = r#"{"error":"config is not a plain UTF-8 string"}"#.to_owned();
            return Ok(to_jstring(env, Some(reply)));
        };
        let mut error: *mut c_char = std::ptr::null_mut();
        // SAFETY: `config` is a live NUL-terminated string and `error` a writable out-pointer.
        let created = unsafe { ffi::runtime_new(config.as_ptr(), &mut error) };
        let reply = if created.is_null() {
            let message = take_string(error).unwrap_or_else(|| "runtime did not start".to_owned());
            serde_json::json!({ "error": message }).to_string()
        } else {
            format!(r#"{{"handle":{}}}"#, created as usize)
        };
        Ok(to_jstring(env, Some(reply)))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

extern "system" fn runtime_free<'local>(
    mut env: EnvUnowned<'local>,
    _this: JObject<'local>,
    runtime: jlong,
) {
    env.with_env(|_env| -> jni::errors::Result<()> {
        // SAFETY: the owner passes a handle from `runtimeNew` that it has not freed.
        unsafe { ffi::runtime_free(handle(runtime)) };
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

extern "system" fn runtime_interrupt<'local>(
    mut env: EnvUnowned<'local>,
    _this: JObject<'local>,
    runtime: jlong,
) {
    env.with_env(|_env| -> jni::errors::Result<()> {
        // SAFETY: a live handle.
        unsafe { ffi::runtime_interrupt(handle(runtime)) };
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

macro_rules! handle_text_methods {
    ($($name:ident;)*) => {$(
        extern "system" fn $name<'local>(
            mut env: EnvUnowned<'local>,
            _this: JObject<'local>,
            runtime: jlong,
        ) -> JString<'local> {
            env.with_env(|env| -> jni::errors::Result<JString<'local>> {
                // SAFETY: a live handle; the returned string is freed by `take_string`.
                let response = take_string(unsafe { ffi::$name(handle(runtime)) });
                Ok(to_jstring(env, response))
            })
            .resolve::<ThrowRuntimeExAndDefault>()
        }
    )*};
}

handle_text_methods! {
    runtime_drain_events;
    runtime_pending_approvals;
    runtime_last_error;
}

extern "system" fn runtime_submit<'local>(
    mut env: EnvUnowned<'local>,
    _this: JObject<'local>,
    runtime: jlong,
    text: JString<'local>,
) -> jint {
    env.with_env(|env| -> jni::errors::Result<jint> {
        let Ok(text) = c_string(env, &text) else {
            return Ok(-1);
        };
        // SAFETY: a live handle and a NUL-terminated string.
        Ok(unsafe { ffi::runtime_submit(handle(runtime), text.as_ptr()) })
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

macro_rules! decision_methods {
    ($($name:ident;)*) => {$(
        extern "system" fn $name<'local>(
            mut env: EnvUnowned<'local>,
            _this: JObject<'local>,
            runtime: jlong,
            id: JString<'local>,
            approved: jboolean,
        ) -> jint {
            env.with_env(|env| -> jni::errors::Result<jint> {
                let Ok(id) = c_string(env, &id) else {
                    return Ok(-1);
                };
                // SAFETY: a live handle and a NUL-terminated string.
                Ok(unsafe { ffi::$name(handle(runtime), id.as_ptr(), approved) })
            })
            .resolve::<ThrowRuntimeExAndDefault>()
        }
    )*};
}

decision_methods! {
    runtime_resolve_approval;
    runtime_resolve_plan;
}

extern "system" fn runtime_resolve_question<'local>(
    mut env: EnvUnowned<'local>,
    _this: JObject<'local>,
    runtime: jlong,
    question_id: JString<'local>,
    answers_json: JString<'local>,
) -> jint {
    env.with_env(|env| -> jni::errors::Result<jint> {
        let (Ok(question_id), Ok(answers_json)) =
            (c_string(env, &question_id), c_string(env, &answers_json))
        else {
            return Ok(-1);
        };
        // SAFETY: a live handle; both strings are NUL-terminated for the call.
        Ok(unsafe {
            ffi::runtime_resolve_question(
                handle(runtime),
                question_id.as_ptr(),
                answers_json.as_ptr(),
            )
        })
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}
