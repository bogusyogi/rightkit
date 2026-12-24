use super::*;

/// Minimum interval between label list reads of one account.
const LABELS_SYNC_INTERVAL_MS: i64 = 15 * 60 * 1000; // 15 min

/// Read the account's label list again. Only a full sync carries it, and that runs only when the
/// History cursor is missing or expired, so a label deleted in Gmail would stay listed. A failed
/// read changes nothing and leaves no stamp, so a later pass tries again.
pub(crate) async fn run_labels_sync_step(
    app: &crate::engine_api::StateRef,
    client_id: &str,
    client_secret: &str,
    account_id: &str,
    refresh: &str,
) {
    let repos = crate::runtime::repos::build_repos(app.clone());
    let key = format!("labels_synced_at:{account_id}");
    let last = match repos.settings.setting_get(&key) {
        Ok(stamp) => stamp.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0),
        Err(e) => return note_store_error("labels_stamp_read", &e),
    };
    if db::now_ms() - last < LABELS_SYNC_INTERVAL_MS {
        return;
    }
    // No lock is held across the network await.
    let google = crate::google::Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh.to_string(),
    );
    let labels = match gmail::list_labels(&google).await.map_err(String::from) {
        Ok(v) => v,
        // The class or status only: the rest is Google's response body.
        Err(e) => {
            return crate::write_perf_diag(&format!(
                "SYNC labels_fetch_failed reason={}",
                e.split(':').next().unwrap_or_default()
            ))
        }
    };
    if let Err(e) = repos
        .write
        .replace_labels_and_stamp(account_id, &labels, &key)
    {
        note_store_error("labels_replace", &e);
    }
}
