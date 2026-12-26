//! `acquisition.approve` and `acquisition.request`: Adrian's approval of one live run, and the stage 1 request that needs it.

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::util::{bad, parse_input, require_channel};
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::ids::{hash16, run_json};
use crate::protocol::{AcqApproveInput, AcqRequestInput};
use crate::store::{AcqTxn, AcquisitionStore, ApprovalRow, RequestRow};
use crate::util::validate_run;
use crate::vocab::ACQ_METHOD_PUBLIC;

/// `acquisition.approve`: records the approval. Replaying the same approval is `replayed: true`.
pub fn approve<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqApproveInput = parse_input(input, "acquisition.approve")?;
    let now = time::now_secs(req.now.as_deref())?;
    validate_run(&req.creator, &req.window, req.max_items, now)?;
    if req.approved_by.trim().is_empty() || req.approval_ref.trim().is_empty() {
        return Err(bad(
            "approved_by and approval_ref are required: say who approved and where",
        ));
    }
    let approval_id = format!(
        "appr.{}",
        hash16(&run_json(
            &req.scope,
            &req.creator,
            &req.window,
            req.max_items
        ))
    );
    let row = ApprovalRow {
        approval_id: approval_id.clone(),
        platform: req.creator.platform.clone(),
        handle: req.creator.handle.clone(),
        profile_url: req.creator.profile_url.clone(),
        window_from: req.window.from.clone(),
        window_to: req.window.to.clone(),
        max_items: req.max_items,
        approved_by: req.approved_by.clone(),
        approval_ref: req.approval_ref.clone(),
        approved_at: time::format_instant(now),
    };
    let inserted = store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<bool, Fail> {
        require_channel(tx, &req.scope)?;
        tx.approval_insert(&req.scope, &row)
    })?;
    Ok(json!({ "approval_id": approval_id, "replayed": !inserted }))
}

/// `acquisition.request`: stage 1. Needs a recorded approval that matches the creator, window and item count, and
/// no cookies. The request id is derived from the run inputs, so the same run always gets the same id.
pub fn request<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqRequestInput = parse_input(input, "acquisition.request")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        if let Some(c) = req.cookies.as_deref() {
            if c != "none" {
                return Err((
                    "cookies_forbidden",
                    "cookies must be none: no cookies from any signed-in profile".to_string(),
                ));
            }
        }
        if req.counters != "none" && req.counters != ACQ_METHOD_PUBLIC {
            return Err(bad("counters must be none or public_page_text"));
        }
        let now = time::now_secs(req.now.as_deref())?;
        validate_run(&req.creator, &req.window, req.max_items, now)?;
        let approval_id = req.approval_id.clone().ok_or_else(|| {
            (
                "approval_required",
                "a live acquisition run needs Adrian's recorded approval (acquisition.approve) for this creator, item count and window".to_string(),
            )
        })?;
        let Some(approved) = tx.approval_get(&req.scope, &approval_id)? else {
            return Err((
                "approval_required",
                format!("no recorded approval {approval_id} in this scope"),
            ));
        };
        if approved.platform != req.creator.platform
            || approved.handle != req.creator.handle
            || approved.profile_url != req.creator.profile_url
            || approved.window_from != req.window.from
            || approved.window_to != req.window.to
            || approved.max_items != req.max_items
        {
            return Err((
                "approval_mismatch",
                "the approval covers a different creator, item count or window than this request"
                    .to_string(),
            ));
        }
        let mut inputs = run_json(&req.scope, &req.creator, &req.window, req.max_items);
        if let Some(map) = inputs.as_object_mut() {
            map.insert("counters".to_string(), json!(req.counters));
        }
        let request_id = format!("req.catalogue.{}", hash16(&inputs));
        let row = RequestRow {
            request_id: request_id.clone(),
            platform: req.creator.platform.clone(),
            handle: req.creator.handle.clone(),
            profile_url: req.creator.profile_url.clone(),
            window_from: req.window.from.clone(),
            window_to: req.window.to.clone(),
            max_items: req.max_items,
            counters: req.counters.clone(),
            approval_id: approval_id.clone(),
            requested_at: time::format_instant(now),
        };
        let inserted = tx.request_insert(&req.scope, &row)?;
        Ok(json!({
            "request_id": request_id,
            "approval_id": approval_id,
            "replayed": !inserted,
            "cookies": "none",
        }))
    })
}
