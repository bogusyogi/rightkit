// Domain command modules. Each is re-exported so `commands::<fn>` paths in the crate's command
// list resolve.

pub(crate) use rightkit_mail_engine::run_blocking;
use tauri::State;

mod pro;
pub use pro::*;

mod agent_approvals;
mod agents;
mod build_identity;
mod compaction;
mod db_health;
pub(crate) mod mail;
mod mailto;
mod people;
mod runtime_health;
mod semantic;
pub(crate) mod settings;
pub(crate) mod workspace;
pub use agent_approvals::*;
pub use agents::*;
pub use build_identity::*;
pub use compaction::*;
pub use db_health::*;
pub use mail::*;
pub use mailto::*;
pub use people::*;
pub use runtime_health::*;
pub use semantic::*;
pub use settings::*;
pub use workspace::*;

/// Open a URL in the system browser (Unsubscribe links, etc.). Restricted to
/// web + mailto schemes so a crafted email body can't launch arbitrary handlers
/// (`nav::external_scheme_allowed`, which also refuses control characters).
///
/// http:// is allowed because Unsubscribe links frequently use plain HTTP; the
/// risk (cleartext traffic) is accepted for one-click unsubscribes from a
/// desktop client where the user sees the final URL in the system browser.
#[tauri::command]
pub async fn open_external(url: String) -> Result<(), String> {
    use rightkit_tauri_shell::opener::{ExternalOpener, SystemOpener};
    let u = url.trim();
    if !rightkit_tauri_shell::nav::external_scheme_allowed(u) {
        return Err("refusing to open a non-web URL".into());
    }
    // A space can smuggle extra arguments to shell-backed URL handlers on some platforms
    // (RA-21); the shell's check covers control characters, not the space.
    if u.contains(' ') {
        return Err("refusing to open a URL containing whitespace or control characters".into());
    }
    // The system handler spawns a process and can stall: keep it off the command thread.
    let u = u.to_string();
    run_blocking("open_external", move || SystemOpener.open(&u)).await?
}
