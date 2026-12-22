//! The app as the host of `rightkit-mail-gateway`: the mail store, mutation guard, settings,
//! HTML stripper, data folder and file scanner behind [`GatewayHost`], and the gated database
//! access ([`ConnAccess`]) over [`AppState`].

use crate::AppState;
use rightkit_db::rusqlite::Connection;
use rightkit_mail_gateway::access::{ConnAccess, LOCKED_MESSAGE};
use rightkit_mail_gateway::host::{
    set_host, AccountEntry, FileScan, GatewayHost, LabelEntry, MutationClass, SearchCursor,
    ThreadHit, ThreadMessage,
};
use std::path::{Path, PathBuf};
use std::sync::Once;

struct Host;

/// Install the gateway host once per process. Every path that reaches the gateway calls this
/// first (core start, shell start and the gated database access below).
pub(crate) fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        set_host(Box::new(Host));
    });
}

impl GatewayHost for Host {
    fn product_name(&self) -> &str {
        crate::host::host().identity.product_name
    }

    fn guard(
        &self,
        conn: &Connection,
        class: MutationClass,
        action: &str,
        account: Option<&str>,
    ) -> Result<(), String> {
        let class = match class {
            MutationClass::SafeMutation => crate::safety::MutationClass::SafeMutation,
            MutationClass::ReversibleMutation => crate::safety::MutationClass::ReversibleMutation,
        };
        crate::safety::guard(conn, class, action, account)
    }

    fn thread_message_ids(
        &self,
        conn: &Connection,
        account: &str,
        thread: &str,
    ) -> Result<Vec<String>, String> {
        crate::db::thread_message_ids(conn, account, thread)
    }

    fn local_add_label(
        &self,
        conn: &Connection,
        account: &str,
        thread: &str,
        label: &str,
    ) -> Result<(), String> {
        crate::db::local_add_label(conn, account, thread, label)
    }

    fn local_drop_label(
        &self,
        conn: &Connection,
        account: &str,
        thread: &str,
        label: &str,
    ) -> Result<(), String> {
        crate::db::local_drop_label(conn, account, thread, label)
    }

    fn set_thread_unread(
        &self,
        conn: &Connection,
        account: &str,
        thread: &str,
    ) -> Result<(), String> {
        crate::db::set_thread_unread(conn, account, thread)
    }

    fn set_thread_read(
        &self,
        conn: &Connection,
        account: &str,
        thread: &str,
    ) -> Result<(), String> {
        crate::db::set_thread_read(conn, account, thread)
    }

    fn set_thread_starred(
        &self,
        conn: &Connection,
        account: &str,
        thread: &str,
        on: bool,
    ) -> Result<(), String> {
        crate::db::set_thread_starred(conn, account, thread, on)
    }

    fn get_setting(&self, conn: &Connection, key: &str) -> Result<Option<String>, String> {
        crate::db::get_setting(conn, key)
    }

    fn set_setting(&self, conn: &Connection, key: &str, value: &str) -> Result<(), String> {
        crate::db::set_setting(conn, key, value)
    }

    fn html_to_text(&self, html: &str) -> String {
        crate::db::fts_text::html_to_text(html)
    }

    fn data_dir(&self) -> PathBuf {
        crate::db::data_dir()
    }

    fn scan_file(&self, path: &Path) -> FileScan {
        use rightkit_fs::malware_scan::{scan_file_with_timeout, ScanVerdict};
        match scan_file_with_timeout(path, None) {
            ScanVerdict::Clean => FileScan::Clean,
            ScanVerdict::Threat => FileScan::Threat,
            _ => FileScan::Unavailable,
        }
    }

    fn list_accounts(&self, conn: &Connection) -> Result<Vec<AccountEntry>, String> {
        Ok(crate::db::list_accounts(conn)?
            .into_iter()
            .map(|a| AccountEntry {
                id: a.id,
                display_name: a.display_name,
            })
            .collect())
    }

    fn search_threads(
        &self,
        conn: &Connection,
        query: &str,
        account: &str,
        before: Option<&SearchCursor>,
        limit: usize,
    ) -> Result<Vec<ThreadHit>, String> {
        Ok(
            crate::db::search_threads_page(conn, query, Some(account), None, None, before, limit)?
                .into_iter()
                .map(|t| ThreadHit {
                    account_id: t.account_id,
                    thread_id: t.thread_id,
                    subject: t.subject,
                    from_name: t.from_name,
                    snippet: t.snippet,
                    matching_message_excerpt: t.matching_message_excerpt,
                    participants: t.participants,
                    attachment_names: t.attachment_names,
                    labels: t.labels,
                    unread: t.unread,
                    starred: t.starred,
                    has_attachments: t.has_attachments,
                    last_message_at: t.last_message_at,
                    message_count: t.message_count,
                    match_count: t.match_count,
                })
                .collect(),
        )
    }

    fn thread_messages(
        &self,
        conn: &Connection,
        account: &str,
        thread: &str,
    ) -> Result<Vec<ThreadMessage>, String> {
        Ok(crate::db::get_thread_messages(conn, account, thread)?
            .into_iter()
            .map(|m| ThreadMessage {
                message_id: m.message_id,
                from_name: m.from_name,
                from_addr: m.from_addr,
                to_addrs: m.to_addrs,
                cc_addrs: m.cc_addrs,
                reply_to: m.reply_to,
                subject: m.subject,
                internal_date: m.internal_date,
                unread: m.unread,
                has_attachments: m.has_attachments,
                body: m.body,
                is_html: m.is_html,
            })
            .collect())
    }

    fn label_catalog(&self, conn: &Connection, account: &str) -> Result<Vec<LabelEntry>, String> {
        Ok(crate::db::list_label_catalog(conn, account)?
            .into_iter()
            .map(|l| LabelEntry {
                id: l.id,
                name: l.name,
                label_type: l.label_type,
                total: l.total,
                unread: l.unread,
            })
            .collect())
    }
}

/// The gate's text for a locked app; the database gate's own text is the app's user-visible one.
fn gate_text(e: String) -> String {
    if crate::db_gate::is_locked_error(&e) {
        LOCKED_MESSAGE.to_string()
    } else {
        e
    }
}

impl ConnAccess for AppState {
    fn is_locked(&self) -> bool {
        install();
        crate::db_gate::is_locked(self)
    }
    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String> {
        install();
        crate::db_gate::with_reader_gated(self, "agent_read", f).map_err(gate_text)
    }
    fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String> {
        install();
        crate::db_gate::with_writer_gated(self, f).map_err(gate_text)
    }
}
