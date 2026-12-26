//! Experiments on content records: the one declared primary metric and the variant summary that names a
//! winner only when every compared variant has enough published occurrences.
use std::collections::BTreeMap;

use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{bad, in_txn, parse_input, require_channel, to_value};
use serde_json::Value;

use crate::commands::record_or_missing;
use crate::protocol::{
    ContentDeclareMetricInput, ContentDeclareMetricOutput, ContentExperimentSummaryInput,
    ContentExperimentSummaryOutput, ContentOccurrence,
};
use crate::rules::{
    clock, compared_value, content_id_of, kind_reasons, kind_winner, metric_name_ok, missing,
    variant_counts, DEFAULT_MIN_OCCURRENCES,
};
use crate::store::ContentStore;
use crate::Fail;

/// The compared value of one published entry, by the 24-hour rule, for the entry's latest complete job.
fn hook_value(
    store: &dyn ContentStore,
    scope: &Scope,
    entry_id: &str,
    metric: &str,
    now: i64,
) -> Result<Option<i128>, Fail> {
    let Some((job_id, published_at)) = store.latest_complete_job(scope, entry_id)? else {
        return Ok(None);
    };
    let observations = store.lifetime_observations(scope, &job_id, metric)?;
    compared_value(&published_at, now, &observations)
}

/// The compared value of every published occurrence that has a calendar entry, keyed by occurrence id.
fn occurrence_values(
    store: &dyn ContentStore,
    scope: &Scope,
    occurrences: &[ContentOccurrence],
    metric: &str,
    now: i64,
) -> Result<BTreeMap<String, i128>, Fail> {
    let mut out = BTreeMap::new();
    for o in occurrences {
        if o.state != "published" {
            continue;
        }
        let Some(entry) = o.calendar_entry_id.as_deref() else {
            continue;
        };
        if let Some(value) = hook_value(store, scope, entry, metric, now)? {
            out.insert(o.occurrence_id.clone(), value);
        }
    }
    Ok(out)
}

/// `content.declare_metric`: names the one primary metric that may decide a record's experiment. Declared once:
/// the same metric again returns the stored declaration (`created` false), a different one is
/// `metric_already_declared`. Only the lifetime window is stored, as the hook test does.
pub fn content_declare_metric(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentDeclareMetricInput = parse_input(input, "content.declare_metric")?;
    let content_id = content_id_of(&req.content_id)?;
    let metric = req.metric.trim().to_string();
    if !metric_name_ok(&metric) {
        return Err(bad(
            "metric must be lowercase letters, digits, underscores or dots, at most 64 characters",
        ));
    }
    let (now, stamp) = clock(req.now.as_deref())?;

    in_txn(store, || -> Result<Value, Fail> {
        require_channel(store, &req.scope)?;
        let scope = &req.scope;
        record_or_missing(store, scope, &content_id, now)?;
        if let Some((existing, declared_at)) = store.declared_metric(scope, &content_id)? {
            if existing != metric {
                return Err((
                    "metric_already_declared",
                    format!("content {content_id} already declares primary metric {existing}"),
                ));
            }
            return to_value(&ContentDeclareMetricOutput {
                scope: scope.clone(),
                content_id: content_id.clone(),
                metric: metric.clone(),
                window: "lifetime".to_string(),
                declared_at,
                created: false,
            });
        }
        store.insert_declared_metric(scope, &content_id, &metric, &stamp)?;
        to_value(&ContentDeclareMetricOutput {
            scope: scope.clone(),
            content_id: content_id.clone(),
            metric: metric.clone(),
            window: "lifetime".to_string(),
            declared_at: stamp.clone(),
            created: true,
        })
    })
}

/// `content.experiment_summary`: counts per variant. With no declared primary metric it names no winner. With a
/// declared metric (content.declare_metric) it names the strict maximum mean of each compared kind, once every
/// variant of that kind has at least `min_occurrences` compared occurrences; a tie or a shortfall is
/// `insufficient_evidence` with the reason.
pub fn content_experiment_summary(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentExperimentSummaryInput = parse_input(input, "content.experiment_summary")?;
    let content_id = content_id_of(&req.content_id)?;
    let min = req.min_occurrences.unwrap_or(DEFAULT_MIN_OCCURRENCES);
    if min < 1 {
        return Err(bad(format!(
            "min_occurrences must be at least 1, got {min}"
        )));
    }
    let (now, _) = clock(req.now.as_deref())?;
    require_channel(store, &req.scope)?;
    let scope = &req.scope;
    if !store.record_exists(scope, &content_id)? {
        return Err(missing("content record", &content_id));
    }
    let primary = store
        .declared_metric(scope, &content_id)?
        .map(|(metric, _)| metric);
    let variants = store.variants_of(scope, &content_id)?;
    let occurrences = store.occurrences_of(scope, &content_id)?;
    let values = match primary.as_deref() {
        Some(metric) => occurrence_values(store, scope, &occurrences, metric, now)?,
        None => BTreeMap::new(),
    };
    let measured = primary.is_some();
    let caption = variant_counts(&variants, "caption", &occurrences, min, measured, &values);
    let cta = variant_counts(&variants, "cta", &occurrences, min, measured, &values);

    let mut reasons = kind_reasons("caption", &caption, min, measured);
    reasons.extend(kind_reasons("cta", &cta, min, measured));
    let mut caption_winner = None;
    let mut cta_winner = None;
    if measured && reasons.is_empty() {
        match kind_winner("caption", &caption) {
            Ok(winner) => caption_winner = winner,
            Err(message) => reasons.push(message),
        }
        match kind_winner("cta", &cta) {
            Ok(winner) => cta_winner = winner,
            Err(message) => reasons.push(message),
        }
    }
    let (verdict, reason) = match (&primary, reasons.is_empty()) {
        (None, true) => (
            "evidence_sufficient",
            "every compared variant meets the minimum; no primary metric is declared, so no winner is named".to_string(),
        ),
        (None, false) => ("insufficient_evidence", reasons.join("; ")),
        (Some(metric), true) => (
            "winner",
            format!("primary metric {metric} decides: the strict maximum mean in each compared kind"),
        ),
        (Some(_), false) => ("insufficient_evidence", reasons.join("; ")),
    };
    to_value(&ContentExperimentSummaryOutput {
        scope: req.scope.clone(),
        content_id,
        min_occurrences: min,
        verdict: verdict.to_string(),
        reason,
        primary_metric: primary,
        caption_winner,
        cta_winner,
        caption,
        cta,
    })
}
