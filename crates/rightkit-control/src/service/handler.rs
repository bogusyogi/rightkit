#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use super::native_window::NativeTarget;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use super::owner;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use super::session::Opened;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use super::viewport::PlacementGate;
use super::{CommandFn, SignedApp};
use rightkit_agent_tools::{AppProfile, CLIENT_APP, ERR_INVALID_ARGS, ERR_NOT_ALLOWED};
use rightkit_daemon::{host, Allowlist, CallContext, Emit, Handler, ServiceConfig, ServiceError};
use rightkit_roots::Suite;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Runtime};

struct PublicDoor<R: Runtime> {
    app: &'static str,
    version: String,
    handle: AppHandle<R>,
    commands: Arc<HashMap<&'static str, CommandFn<R>>>,
    profile: AppProfile,
    signed_apps: Arc<Vec<SignedApp>>,
    owner_session: bool,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn start<R: Runtime>(
    handle: &AppHandle<R>,
    app: &'static str,
    owner: Option<&'static Opened>,
    commands: Arc<HashMap<&'static str, CommandFn<R>>>,
    signed_apps: Arc<Vec<SignedApp>>,
    natives: Arc<Vec<NativeTarget>>,
    placement: Arc<PlacementGate>,
    storage_keys: &'static [&'static str],
) -> Result<(), Box<dyn std::error::Error>> {
    let suite = match Suite::resolve() {
        Ok(suite) => suite,
        Err(e) if owner.is_none() => {
            eprintln!("rightkit-control: the public door of {app} did not start: {e}");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let version = handle.package_info().version.to_string();
    host_public(
        handle,
        &suite,
        app,
        &version,
        commands,
        signed_apps,
        owner.is_some(),
    )?;
    if let Some(opened) = owner {
        owner::host_owner(
            handle,
            &suite,
            app,
            &version,
            opened,
            natives,
            placement,
            storage_keys,
        )?;
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn start<R: Runtime>(
    handle: &AppHandle<R>,
    app: &'static str,
    commands: Arc<HashMap<&'static str, CommandFn<R>>>,
    signed_apps: Arc<Vec<SignedApp>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let suite = match Suite::resolve() {
        Ok(suite) => suite,
        Err(e) => {
            eprintln!("rightkit-control: the public door of {app} did not start: {e}");
            return Ok(());
        }
    };
    let version = handle.package_info().version.to_string();
    host_public(handle, &suite, app, &version, commands, signed_apps, false)
}

fn host_public<R: Runtime>(
    handle: &AppHandle<R>,
    suite: &Suite,
    app: &'static str,
    version: &str,
    commands: Arc<HashMap<&'static str, CommandFn<R>>>,
    signed_apps: Arc<Vec<SignedApp>>,
    owner_session: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let service = format!("control-{app}");
    let mut allow = Allowlist::new().allow(CLIENT_APP, ["health", "command"]);
    for entry in signed_apps.iter() {
        allow = allow.allow(entry.app, ["health", "command"]);
    }
    let svc = PublicDoor {
        app,
        version: version.to_string(),
        handle: handle.clone(),
        commands,
        profile: AppProfile::for_app(app),
        signed_apps,
        owner_session,
    };
    let cfg = ServiceConfig::new(&service, &format!("control:{app}"), 0, version, allow);
    match host(suite, cfg, Arc::new(svc)) {
        Ok(hosted) => {
            std::mem::forget(hosted);
            Ok(())
        }
        Err(e) if !owner_session => {
            eprintln!("rightkit-control: the public door of {app} did not start: {e}");
            Ok(())
        }
        Err(e) => Err(Box::new(e)),
    }
}

fn not_allowed(what: &str, app: &str) -> ServiceError {
    ServiceError::new(ERR_NOT_ALLOWED, format!("{what} is not exposed for {app}"))
}

fn command_args(params: &Value) -> Value {
    match params.get("args") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Value::Null
            } else if t.starts_with('{') || t.starts_with('[') {
                serde_json::from_str(t).unwrap_or_else(|_| Value::String(s.clone()))
            } else {
                Value::String(s.clone())
            }
        }
        Some(other) => other.clone(),
    }
}

impl<R: Runtime> Handler for PublicDoor<R> {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        match method {
            "health" => Ok(self.health()),
            "command" => self.public_command(cx, params).map_err(|e| *e),
            _ => Err(not_allowed(&format!("method `{method}`"), self.app)),
        }
    }
}

impl<R: Runtime> PublicDoor<R> {
    fn health(&self) -> Value {
        json!({
            "ok": true,
            "app": self.app,
            "version": self.version,
            "ownerSession": self.owner_session,
            "protocol": crate::PROTOCOL,
        })
    }

    // The error is boxed: ServiceError is large (clippy result_large_err); handle() unboxes it.
    fn public_command(&self, cx: &CallContext, params: &Value) -> Result<Value, Box<ServiceError>> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name.is_empty() {
            return Err(Box::new(ServiceError::new(
                ERR_INVALID_ARGS,
                "missing 'name'",
            )));
        }
        let refuse = || not_allowed(&format!("command `{name}`"), self.app);
        if !self.profile.command_permitted(name) {
            return Err(Box::new(refuse()));
        }
        if cx.app() != CLIENT_APP {
            let Some(entry) = self.signed_apps.iter().find(|e| e.app == cx.app()) else {
                return Err(Box::new(refuse()));
            };
            if !entry.commands.contains(&name) {
                return Err(Box::new(refuse()));
            }
            if cx.verify_peer_signed(&entry.signer).is_err() {
                return Err(Box::new(refuse()));
            }
        }
        let Some(f) = self.commands.get(name) else {
            return Err(Box::new(refuse()));
        };
        f(&self.handle, command_args(params))
            .map_err(|e| Box::new(ServiceError::new(e.code, e.message)))
    }
}
