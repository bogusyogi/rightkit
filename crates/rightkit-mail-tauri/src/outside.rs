//! The hold on outside changes (`rightkit_mail_engine::outside`), applied to the shell's commands.

use rightkit_mail_engine::outside::{held, log_refusal, HELD};

/// The shell's command handler, refusing the commands that would reach a server, another program
/// or an OS registration before their own code runs. Plugin commands do not pass through here.
pub(crate) fn guard_commands<F>(
    handler: F,
) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static
where
    F: Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static,
{
    /// Status reads (`rightkit_license_status`, `rightkit_update_status`) are not listed.
    const REFUSED: &[&str] = &[
        // Sign-in creates a grant at Google.
        "add_account",
        "reauth_account",
        // Unsubscribe and reply links act in the person's signed-in browser.
        "open_external",
        // Sends mail now.
        "outbox_send_again",
        // Paid third parties.
        "translate_text",
        "ai_run",
        // Licence calls reach the server before they save.
        "rightkit_license_activate",
        "rightkit_license_refresh",
        "rightkit_license_deactivate",
        "rightkit_license_request_trial",
        "rightkit_license_retry_pending_releases",
        "rightkit_license_link_request",
        "rightkit_license_link_redeem",
        "rightkit_update_check",
        "rightkit_update_release_status",
        "rightkit_update_download",
        "rightkit_update_install",
        // An OS file and mailto association.
        "rk_shell_associations_set",
        "mailto_set",
    ];
    move |invoke| {
        if held() {
            let command = invoke.message.command();
            if let Some(name) = REFUSED.iter().find(|name| **name == command) {
                log_refusal(name);
                invoke.resolver.reject(HELD);
                return true;
            }
            // Launch at login is an OS registration too. A null `enabled` only reads it.
            if command == "rk_shell_autostart" && sets_autostart(invoke.message.payload()) {
                log_refusal(command);
                invoke.resolver.reject(HELD);
                return true;
            }
        }
        handler(invoke)
    }
}

fn sets_autostart(payload: &tauri::ipc::InvokeBody) -> bool {
    match payload {
        tauri::ipc::InvokeBody::Json(args) => args.get("enabled").is_some_and(|v| !v.is_null()),
        tauri::ipc::InvokeBody::Raw(_) => true,
    }
}
