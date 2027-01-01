use super::*;

// L7: repo methods added to convert the last four sync-path direct-lock
// holdouts (`sync::purge_due_snoozes`, `sync::fetch_sent_into_mirror`,
// `sync::run_backfill_step`, `sync::run_contacts_sync_step`) off
// `state.inner.lock()` and onto the repos facade. Split into its own file so
// `sqlite.rs` stays under the 400-line module cap.

impl SqliteMailWriteRepo {
    /// Housekeeping: take the snoozes whose time has passed, for
    /// `sync::take_due_snoozes` (L7).
    pub fn take_due_snoozes(&self) -> Result<Vec<db::DueSnooze>, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let r = with_writer(app, db::take_due_snoozes);
        record(OP_PURGE_EXPIRED_SNOOZES, started);
        r
    }

    /// The account's freshly fetched label list and the time it was read, for
    /// `sync::run_labels_sync_step`.
    pub fn replace_labels_and_stamp(
        &self,
        account_id: &str,
        labels: &[crate::gmail::LabelInfo],
        stamp_key: &str,
    ) -> Result<(), String> {
        with_writer(&self.app, |conn| {
            db::replace_labels(conn, account_id, labels)?;
            db::set_setting(conn, stamp_key, &db::now_ms().to_string())
        })
    }
    /// Store what fetching the missing messages again brought (`db::apply_refetched`).
    pub fn apply_refetched(
        &self,
        account_id: &str,
        fetched: crate::gmail::Refetched,
    ) -> Result<usize, String> {
        with_writer(&self.app, |conn| {
            db::apply_refetched(conn, account_id, fetched)
        })
    }
    /// The account's new unread inbox mail since the last call (`db::take_new_mail`).
    pub fn take_new_mail(&self, account_id: &str) -> Result<db::NewMail, String> {
        let app = &self.app;
        with_writer(app, |conn| db::take_new_mail(conn, account_id))
    }

    /// Append one audit_log row about something that already happened elsewhere and changed nothing
    /// here. A failure goes to the performance log. A mailbox change uses `db::audit` in its own
    /// transaction instead.
    pub fn audit(&self, kind: &str, account_id: Option<&str>, detail: &str) {
        let started = std::time::Instant::now();
        let app = &self.app;
        let k = kind.to_string();
        let a = account_id.map(str::to_string);
        let d = detail.to_string();
        let written = with_writer(app, move |c| db::audit(c, &k, a.as_deref(), &d));
        if let Err(e) = written {
            if !crate::db_gate::is_locked_error(&e) {
                crate::write_perf_diag(&format!("audit_write_failed kind={kind} reason={e}"));
            }
        }
        record(OP_AUDIT, started);
    }

    /// Replace an account's cached-contacts batch and stamp the throttle
    /// setting in one writer-lock acquisition. `db::cache_contacts` needs a
    /// `&mut Connection` (it opens its own transaction), so this is the one
    /// write-repo method that goes through `with_writer_mut` instead of
    /// `with_writer`. Used by `sync::run_contacts_sync_step` (L7) so the
    /// mutable-conn case no longer reaches into `state.inner.lock()`
    /// directly.
    pub fn cache_contacts_and_stamp(
        &self,
        account_id: &str,
        contacts: &[db::CachedContact],
        stamp_key: &str,
    ) -> Result<(), String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let key = stamp_key.to_string();
        let now = db::now_ms().to_string();
        let r = with_writer_mut(app, move |c| {
            db::cache_contacts(c, &aid, contacts)?;
            db::set_setting(c, &key, &now)
        });
        record(OP_CACHE_CONTACTS_AND_STAMP, started);
        r
    }
}

/// Same as `with_writer` (defined in `sqlite.rs`) but hands the closure a
/// `&mut Connection`. Reserved for the handful of `db::` functions that open
/// their own transaction via `Connection::transaction()` (which needs
/// `&mut`), e.g. `cache_contacts` and `remove_account_tx`.
pub(crate) fn with_writer_mut<T>(
    app: &StateRef,
    f: impl FnOnce(&mut rightkit_db::rusqlite::Connection) -> Result<T, String>,
) -> Result<T, String> {
    crate::db_gate::with_writer_mut_gated(state_of(app), f)
}
