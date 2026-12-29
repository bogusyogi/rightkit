#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use super::owner;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use super::session::Opened;
use super::{CommandFn, SignedApp};
use rightkit_agent_tools::ERR_NOT_ALLOWED;
use rightkit_daemon::ServiceError;
use rightkit_roots::Suite;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Runtime};

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn start<R: Runtime>(
    handle: &AppHandle<R>,
    app: &'static str,
    owner: Option<&'static Opened>,
    commands: Arc<HashMap<&'static str, CommandFn<R>>>,
    signed_apps: Arc<Vec<SignedApp>>,
    parts: owner::OwnerParts,
) -> Result<(), Box<dyn std::error::Error>> {
    let suite = match super::session::suite(owner) {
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
        owner::host_owner(handle, &suite, app, &version, opened, parts)?;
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
    use rightkit_agent_tools::{serve_public_commands, PublicCaller, PublicCommands};

    let mut spec = PublicCommands::new(app, version, commands.keys().copied().collect());
    spec.callers = signed_apps
        .iter()
        .map(|entry| PublicCaller {
            app: entry.app,
            commands: entry.commands,
            signer: entry.signer.clone(),
        })
        .collect();
    spec.health_extra.insert("version".into(), json!(version));
    spec.health_extra
        .insert("ownerSession".into(), json!(owner_session));
    spec.health_extra
        .insert("protocol".into(), json!(crate::PROTOCOL));
    let handle = handle.clone();
    let hosted = serve_public_commands(suite, spec, move |_cx, name, args| {
        let Some(command) = commands.get(name) else {
            return Err(ServiceError::new(
                ERR_NOT_ALLOWED,
                "command is not registered",
            ));
        };
        command(&handle, args).map_err(|error| ServiceError::new(error.code, error.message))
    });
    match hosted {
        Ok(hosted) => {
            std::mem::forget(hosted);
            Ok(())
        }
        Err(e) if !owner_session => {
            eprintln!("rightkit-control: the public door of {app} did not start: {e}");
            Ok(())
        }
        Err(e) => Err(e),
    }
}
