//! `acquisition.correlate`: one correlation row per item, from its latest plays counter whose provenance permits
//! correlation, and its stored labels. A counter from another source is `source_forbidden`.

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{parse_input, require_channel};
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::labels::labels_of;
use crate::protocol::AcqCorrelateInput;
use crate::store::{AcqTxn, AcquisitionStore, CorrelationRow, Permitted};

/// Writes the correlation row of one item inside an open transaction. `now` is the stored instant text.
/// The first row for an item is kept: a re-run returns `replayed: true` and writes nothing.
pub fn correlate_in(
    tx: &dyn AcqTxn,
    scope: &Scope,
    platform: &str,
    item_id: &str,
    now: &str,
) -> Result<Value, Fail> {
    let Some(plays) = tx.plays_of(scope, platform, item_id, Permitted::Correlation)? else {
        return Err(if tx.any_plays(scope, platform, item_id)? {
            (
                "source_forbidden",
                "the item's plays counters come from a source not permitted for correlation"
                    .to_string(),
            )
        } else {
            ("no_counter", format!("item {item_id} has no plays counter"))
        });
    };
    let Some(labels) = labels_of(tx, scope, platform, item_id)? else {
        return Err(("no_labels", format!("item {item_id} has no labels")));
    };
    let provenance = json!({
        "method": plays.method,
        "source": plays.source,
        "observedAt": plays.observed_at,
    });
    let inserted = tx.correlation_insert(
        scope,
        platform,
        item_id,
        &CorrelationRow {
            plays: plays.plays,
            plays_provenance_json: provenance.to_string(),
            labels_json: labels.to_string(),
            correlated_at: now.to_string(),
        },
    )?;
    Ok(json!({
        "item_id": item_id,
        "plays": plays.plays,
        "playsProvenance": provenance,
        "replayed": !inserted,
    }))
}

/// `acquisition.correlate`.
pub fn correlate<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqCorrelateInput = parse_input(input, "acquisition.correlate")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let now = time::format_instant(time::now_secs(req.now.as_deref())?);
        correlate_in(tx, &req.scope, &req.platform, &req.item_id, &now)
    })
}
