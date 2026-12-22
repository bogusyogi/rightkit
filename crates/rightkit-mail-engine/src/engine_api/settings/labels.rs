//! Gmail label handlers of the settings group (split out to keep the file under budget).

use super::*;

// ─── Gmail labels ──────────────────────────────────────────────────────────

req!(LabelName { name: String });

pub(super) fn gmail_create_label(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: LabelName = parse(GMAIL_CREATE_LABEL, params)?;
    finish((|| {
        if p.name.trim().is_empty() {
            return Err("label needs a name".to_string());
        }
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::SafeMutation,
            "create_label",
            &p.account_id,
        )?;
        block_on(crate::labels::create_label(
            &cid, &secret, &refresh, &p.name,
        ))
    })())
}

req!(LabelRename {
    label_id: String,
    new_name: String
});

pub(super) fn gmail_rename_label(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: LabelRename = parse(GMAIL_RENAME_LABEL, params)?;
    finish((|| {
        if p.new_name.trim().is_empty() {
            return Err("label needs a name".to_string());
        }
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::SafeMutation,
            "rename_label",
            &p.account_id,
        )?;
        block_on(crate::labels::rename_label(
            &cid,
            &secret,
            &refresh,
            &p.label_id,
            &p.new_name,
        ))
    })())
}

req!(LabelRef { label_id: String });

pub(super) fn gmail_delete_label(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: LabelRef = parse(GMAIL_DELETE_LABEL, params)?;
    finish((|| {
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::ReversibleMutation,
            "delete_label",
            &p.account_id,
        )?;
        block_on(crate::labels::delete_label(
            &cid,
            &secret,
            &refresh,
            &p.label_id,
        ))
    })())
}

req!(LabelColor {
    label_id: String,
    background: String,
    text: String
});

pub(super) fn gmail_set_label_color(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: LabelColor = parse(GMAIL_SET_LABEL_COLOR, params)?;
    finish((|| {
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::SafeMutation,
            "set_label_color",
            &p.account_id,
        )?;
        block_on(crate::labels::set_label_color(
            &cid,
            &secret,
            &refresh,
            &p.label_id,
            &p.background,
            &p.text,
        ))
    })())
}
