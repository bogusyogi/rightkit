//! The Tauri side of a desktop mail app built on `rightkit-mail-engine`: the command wrappers
//! under their frozen names, one invoke handler for them and the shell's own, the event bridge,
//! the approval announcement, the image protocol responder, the app-lock commands and the quit
//! hand-off, and in [`shell`] the whole desktop start over them.
//!
//! An app calls [`shell::run`] with its [`shell::ShellConfig`]. One that builds its own shell keeps
//! this order: `host::install`, [`verify_at_startup`], `ipc::start`, then a builder with
//! [`image_protocol`], [`setup`] inside its setup closure and [`invoke_handler`].

mod app_lock;
mod approval;
mod auto_lock;
mod bridge;
mod commands;
mod focus;
mod image;
mod new_mail;
mod outside;
mod quit;
pub mod shell;

use std::sync::Arc;

use rightkit_app_lock::AppLockStatus;
use rightkit_mail_engine::events::{event_hub, EventSink};
use rightkit_mail_engine::health::{AppLockService, RuntimeHost};
use tauri::Manager;

pub use crate::app_lock::{verify_at_startup, verify_stored_lock, StartupLock};
pub use crate::image::image_protocol;

/// What the app supplies: its window label and its wording.
#[derive(Clone, Copy)]
pub struct MailTauriConfig {
    /// The window that owns the OS verification prompt.
    pub main_label: &'static str,
    /// The notification shown when an agent asks for approval. Fixed text, never mail content.
    pub approval_title: &'static str,
    pub approval_body: &'static str,
    /// The start-up lock status ([`verify_at_startup`]); used only while the engine cannot be
    /// asked and has answered nothing yet.
    pub startup_lock: fn() -> AppLockStatus,
}

/// The one list of mail commands: the handler and the names both come from it.
macro_rules! mail_commands {
    ($($command:tt)*) => {
        const LISTED: &str = stringify!($($command)*);

        fn listed_handler(
        ) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
            rightkit_tauri_shell::handler![$($command)*]
        }
    };
}

mail_commands! {
    commands::db_health,
    commands::writer_busy,
    app_lock::app_lock_status,
    app_lock::set_app_lock_enabled,
    app_lock::unlock_app,
    app_lock::lock_app,
    auto_lock::set_auto_lock,
    commands::set_google_client_id,
    commands::append_diag,
    commands::has_google_client_id,
    commands::set_google_client_secret,
    commands::has_google_client_secret,
    commands::list_accounts,
    commands::remove_account,
    commands::add_account,
    commands::reauth_account,
    commands::list_threads,
    commands::count_threads,
    commands::list_labels,
    commands::get_image_policy,
    commands::set_image_policy,
    commands::clear_image_cache,
    commands::get_block_trackers,
    commands::set_block_trackers,
    commands::unread_counts,
    commands::get_thread,
    commands::search_threads,
    commands::mark_thread_read,
    commands::mark_thread_unread,
    commands::archive_thread,
    commands::trash_thread,
    commands::mute_thread,
    commands::unmute_thread,
    commands::inline_image_refs,
    commands::fetch_remote_image,
    commands::set_account_display,
    commands::folder_count,
    quit::finish_quit,
    commands::destructive_enabled,
    commands::rotate_db_key,
    commands::agents_list,
    commands::agent_pair,
    commands::agent_revoke,
    commands::agent_audit_list,
    commands::agent_set_profile,
    commands::agent_label_drafts,
    commands::agent_set_label_drafts,
    commands::agent_clear_exports,
    commands::agent_import_file,
    commands::agent_approvals_pending,
    commands::agent_approval_card,
    commands::agent_approval_approve,
    commands::agent_approval_deny,
    commands::compaction_status,
    commands::compact_database,
    commands::archive_progress,
    commands::start_download_all,
    commands::cancel_download_all,
    commands::bulk_action,
    commands::open_external,
    commands::mailto_status,
    commands::mailto_set,
    commands::thread_labels,
    commands::list_aliases,
    commands::send_email,
    commands::list_calendars,
    commands::list_events,
    commands::create_event,
    commands::update_event,
    commands::delete_event,
    commands::truncate_event_series,
    commands::rsvp_event,
    commands::message_invite,
    commands::answer_invite,
    commands::list_tasks,
    commands::workspace::drive::list_drive_files,
    commands::workspace::drive::drive_storage_quota,
    commands::workspace::drive::drive_attach_file,
    commands::workspace::drive::drive_upload,
    commands::workspace::drive::drive_download,
    commands::workspace::drive::drive_create_folder,
    commands::workspace::drive::drive_rename,
    commands::workspace::drive::drive_move,
    commands::workspace::drive::drive_trash,
    commands::workspace::drive::drive_share,
    commands::workspace::drive::drive_list_permissions,
    commands::workspace::drive::drive_revoke_permission,
    commands::create_meet,
    commands::list_attachments,
    commands::preview_attachment,
    commands::download_attachment,
    commands::save_attachment_to_drive,
    commands::scan_file,
    commands::clear_attachment_cache,
    commands::get_raw_message,
    commands::download_eml,
    commands::save_text_download,
    commands::save_draft,
    commands::find_draft_id,
    commands::snooze_thread,
    commands::unsnooze_thread,
    commands::schedule_send,
    commands::relabel,
    commands::undo_labels,
    commands::get_signature,
    commands::set_signature,
    commands::block_sender,
    commands::list_filters,
    commands::delete_filter,
    commands::filter_skip_inbox,
    commands::settings::gmail_labels::gmail_create_label,
    commands::settings::gmail_labels::gmail_rename_label,
    commands::settings::gmail_labels::gmail_delete_label,
    commands::settings::gmail_labels::gmail_set_label_color,
    commands::settings::mail_settings::get_vacation,
    commands::settings::mail_settings::update_vacation,
    commands::settings::mail_settings::list_forwarding_addresses,
    commands::lookup_contact,
    commands::search_recipients,
    commands::warm_people_cache,
    commands::list_all_contacts,
    commands::create_contact,
    commands::update_contact,
    commands::merge_contacts,
    commands::delete_contact,
    commands::list_contact_groups,
    commands::expand_contact_group,
    commands::create_task,
    commands::list_task_lists,
    commands::create_task_in,
    commands::set_task_status,
    commands::delete_task,
    commands::create_task_list,
    commands::rename_task_list,
    commands::delete_task_list,
    commands::clear_completed_tasks,
    commands::free_busy,
    commands::list_outbox,
    commands::cancel_outbox,
    commands::outbox_send_again,
    commands::delete_drafts,
    commands::discard_gmail_draft,
    commands::local_draft_put,
    commands::local_draft_list,
    commands::local_draft_get,
    commands::local_draft_delete,
    commands::create_filter_full,
    commands::replace_filter,
    commands::translate_text,
    commands::set_translate_key,
    commands::ai_run,
    commands::set_ai_key,
    commands::set_ai_config,
    commands::trust_check,
    commands::sync_account,
    commands::sync_all,
    commands::load_older,
    commands::runtime_health,
    commands::build_info,
    commands::semantic_status,
    commands::semantic_index_status,
    commands::set_semantic_enabled,
    commands::semantic_index_progress,
    commands::reindex_semantic,
    commands::semantic_search,
    commands::semantic_model_status,
    commands::install_semantic_model,
    commands::data_dir_path,
    commands::held_work_list,
    commands::held_work_send_again,
    commands::held_work_discard
}

/// All mail commands plus the shell's own, with outside changes refused while they are held.
/// Tauri accepts one handler, so this is the whole handler.
pub fn invoke_handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    outside::guard_commands(listed_handler())
}

/// The names of the mail commands, as the webview calls them. The shell's `rk_shell_*` and
/// `rightkit_*` commands are not listed.
pub fn command_names() -> Vec<&'static str> {
    LISTED
        .split(',')
        .filter_map(|path| path.rsplit(':').next())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect()
}

/// Event hub, bridge, engine handle and lock health. Call inside the app's own setup closure,
/// after `ipc::start` succeeded.
pub fn setup(
    app: &mut tauri::App<tauri::Wry>,
    config: MailTauriConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(config);
    // Sends each engine event to the window as it arrives.
    let window = Arc::new(bridge::ShellEventBridge::new(app.handle().clone(), config));
    // Engine-side hub: every handler and job publishes to it; one thread forwards to the bridge.
    let hub = Arc::new(event_hub());
    let forwarded = hub.subscribe().forward("event-hub-pump", move |item| {
        if let rightkit_daemon::subscription::Received::Event(event) = item {
            EventSink::emit(window.as_ref(), event);
        }
    });
    if let Err(e) = forwarded {
        rightkit_mail_engine::write_perf_diag(&format!("event hub pump thread spawn failed: {e}"));
    }
    let sink: Arc<dyn EventSink> = hub.clone();
    app.manage(hub);
    // Commands forward through the engine handle. It is the IPC transport to the engine process,
    // and its event pump feeds this hub.
    let engine = rightkit_mail_engine::ipc::engine(sink)
        .ok_or("the mail engine is not running, so the engine cannot be reached")?;
    app.manage(auto_lock::AutoLock::start(
        app.handle().clone(),
        engine.transport(),
    )?);
    app.manage(engine);
    // The engine process runs sync and the outbox and reports their health (`runtime.health`);
    // the shell's host holds only the app-lock row.
    let app_lock = Arc::new(AppLockService::new(
        rightkit_mail_engine::ipc::last_known_lock_status,
    ));
    let mut services = RuntimeHost::new();
    services.register_service(app_lock)?;
    app.manage(services);
    focus::watch(app.handle(), config.main_label);
    Ok(())
}

#[cfg(test)]
mod command_guard_tests;
