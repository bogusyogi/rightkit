//! Group 3, settings: Google client credentials, image/tracker/destructive
//! preferences, account display and signatures, plus the Gmail-side settings
//! surfaces (filters, labels, vacation, forwarding). Each moved from
//! `commands/settings*` with the same gate, guard, audit class, timing label
//! and error strings. Account, OAuth, rekey and shell-only commands (logs,
//! reveal, image cache) stay out of this group.
//!
//! Gmail calls go through `block_on` on the blocking pool; the refresh token
//! comes through `ctx.remote()`, so tests can fake the credential store.

use std::time::Instant;

use serde::Deserialize;
use serde_json::Value;

pub(super) use super::block_on;
use super::creds::{
    embedded_client_id, embedded_client_secret, read_creds_from_conn, CLIENT_ID_KEY,
    CLIENT_SECRET_KEY,
};
use super::db_timing::{report_if_slow, DbConn};
use super::{finish, guard_on_writer, parse, EngineCtx, EngineError, Handler};
use crate::db;
use crate::safety::{self, MutationClass};

/// A params struct that always starts with `account_id`.
macro_rules! req {
    ($name:ident { $($f:ident: $t:ty),* $(,)? }) => {
        #[derive(Deserialize)]
        struct $name {
            account_id: String,
            $($f: $t),*
        }
    };
}

pub(crate) const SET_GOOGLE_CLIENT_ID: &str = "settings.set_google_client_id";
pub(crate) const HAS_GOOGLE_CLIENT_ID: &str = "settings.has_google_client_id";
pub(crate) const SET_GOOGLE_CLIENT_SECRET: &str = "settings.set_google_client_secret";
pub(crate) const HAS_GOOGLE_CLIENT_SECRET: &str = "settings.has_google_client_secret";
pub(crate) const GET_IMAGE_POLICY: &str = "settings.get_image_policy";
pub(crate) const SET_IMAGE_POLICY: &str = "settings.set_image_policy";
pub(crate) const GET_BLOCK_TRACKERS: &str = "settings.get_block_trackers";
pub(crate) const SET_BLOCK_TRACKERS: &str = "settings.set_block_trackers";
pub(crate) const DESTRUCTIVE_ENABLED: &str = "settings.destructive_enabled";
pub(crate) const SET_ACCOUNT_DISPLAY: &str = "settings.set_account_display";
pub(crate) const GET_SIGNATURE: &str = "settings.get_signature";
pub(crate) const SET_SIGNATURE: &str = "settings.set_signature";
pub(crate) const BLOCK_SENDER: &str = "settings.block_sender";
pub(crate) const LIST_FILTERS: &str = "settings.list_filters";
pub(crate) const DELETE_FILTER: &str = "settings.delete_filter";
pub(crate) const FILTER_SKIP_INBOX: &str = "settings.filter_skip_inbox";
pub(crate) const CREATE_FILTER_FULL: &str = "settings.create_filter_full";
pub(crate) const REPLACE_FILTER: &str = "settings.replace_filter";
pub(crate) const GMAIL_CREATE_LABEL: &str = "settings.gmail_create_label";
pub(crate) const GMAIL_RENAME_LABEL: &str = "settings.gmail_rename_label";
pub(crate) const GMAIL_DELETE_LABEL: &str = "settings.gmail_delete_label";
pub(crate) const GMAIL_SET_LABEL_COLOR: &str = "settings.gmail_set_label_color";
pub(crate) const GET_VACATION: &str = "settings.get_vacation";
pub(crate) const UPDATE_VACATION: &str = "settings.update_vacation";
pub(crate) const LIST_FORWARDING_ADDRESSES: &str = "settings.list_forwarding_addresses";

mod labels;
use labels::{gmail_create_label, gmail_delete_label, gmail_rename_label, gmail_set_label_color};

const IMAGE_POLICY_KEY: &str = "show_remote_images";
const BLOCK_TRACKERS_KEY: &str = "block_email_trackers";

/// This group's methods; `method_table()` folds them in like the others.
pub(super) fn methods() -> Vec<(&'static str, Handler)> {
    vec![
        (SET_GOOGLE_CLIENT_ID, set_google_client_id as Handler),
        (HAS_GOOGLE_CLIENT_ID, has_google_client_id as Handler),
        (
            SET_GOOGLE_CLIENT_SECRET,
            set_google_client_secret as Handler,
        ),
        (
            HAS_GOOGLE_CLIENT_SECRET,
            has_google_client_secret as Handler,
        ),
        (GET_IMAGE_POLICY, get_image_policy as Handler),
        (SET_IMAGE_POLICY, set_image_policy as Handler),
        (GET_BLOCK_TRACKERS, get_block_trackers as Handler),
        (SET_BLOCK_TRACKERS, set_block_trackers as Handler),
        (DESTRUCTIVE_ENABLED, destructive_enabled as Handler),
        (SET_ACCOUNT_DISPLAY, set_account_display as Handler),
        (GET_SIGNATURE, get_signature as Handler),
        (SET_SIGNATURE, set_signature as Handler),
        (BLOCK_SENDER, block_sender as Handler),
        (LIST_FILTERS, list_filters as Handler),
        (DELETE_FILTER, delete_filter as Handler),
        (FILTER_SKIP_INBOX, filter_skip_inbox as Handler),
        (CREATE_FILTER_FULL, create_filter_full as Handler),
        (REPLACE_FILTER, replace_filter as Handler),
        (GMAIL_CREATE_LABEL, gmail_create_label as Handler),
        (GMAIL_RENAME_LABEL, gmail_rename_label as Handler),
        (GMAIL_DELETE_LABEL, gmail_delete_label as Handler),
        (GMAIL_SET_LABEL_COLOR, gmail_set_label_color as Handler),
        (GET_VACATION, get_vacation as Handler),
        (UPDATE_VACATION, update_vacation as Handler),
        (
            LIST_FORWARDING_ADDRESSES,
            list_forwarding_addresses as Handler,
        ),
    ]
}

// ─── Shared helpers (also used by the workspace group) ─────────────────────

/// Client id, secret and the account's refresh token, or a clear error. The
/// reader lookup swallows its own failure like the command layer did.
pub(super) fn workspace_creds(
    ctx: &EngineCtx,
    account_id: &str,
) -> Result<(String, String, String), String> {
    let (cid, secret) = ctx
        .read("with_reader", |c| Ok(read_creds_from_conn(c)))
        .unwrap_or(None)
        .ok_or("no Google credentials configured")?;
    let refresh = ctx
        .remote()
        .refresh_token(account_id)
        .ok_or("no stored refresh token for account")?;
    Ok((cid, secret, refresh))
}

/// Guard (audit INSERT on the briefly-locked writer), then resolve creds.
pub(super) fn guard_and_creds(
    ctx: &EngineCtx,
    class: MutationClass,
    action: &str,
    account_id: &str,
) -> Result<(String, String, String), String> {
    guard_on_writer(ctx.state(), class, action, Some(account_id))?;
    workspace_creds(ctx, account_id)
}

/// Writer call with the command layer's slow-call label (`with_conn_async`).
fn write_op<T>(
    ctx: &EngineCtx,
    op: &'static str,
    f: impl FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String>,
) -> Result<T, String> {
    let start = Instant::now();
    let mut run: Option<(Instant, Instant)> = None;
    let out = ctx.write(|c| {
        let acquired = Instant::now();
        let result = f(c);
        run = Some((acquired, Instant::now()));
        result
    });
    if let Some((acquired, done)) = run {
        report_if_slow(
            op,
            DbConn::Writer,
            acquired.duration_since(start),
            done.duration_since(acquired),
        );
    }
    out
}

#[derive(Deserialize)]
struct Acct {
    account_id: String,
}

// ─── Google client credentials ─────────────────────────────────────────────

#[derive(Deserialize)]
struct ClientId {
    client_id: String,
}

fn set_google_client_id(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ClientId = parse(SET_GOOGLE_CLIENT_ID, params)?;
    let trimmed = p.client_id.trim().to_string();
    if trimmed.is_empty() {
        return finish::<()>(Err("client id is empty".into()));
    }
    finish(write_op(ctx, "set_google_client_id", |c| {
        db::set_setting(c, CLIENT_ID_KEY, &trimmed)
    }))
}

/// Mirrors `resolve_creds_from_conn`: a DB value wins, else the embedded
/// constant. A DB that cannot be read is an error, never "absent".
fn has_setting(
    ctx: &EngineCtx,
    op: &'static str,
    key: &str,
    embedded: bool,
) -> Result<bool, String> {
    ctx.read(op, |c| {
        let db_has = db::get_setting(c, key)?.filter(|v| !v.is_empty()).is_some();
        Ok(db_has || embedded)
    })
}

fn has_google_client_id(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let has = has_setting(
        ctx,
        "has_google_client_id",
        CLIENT_ID_KEY,
        embedded_client_id().is_some(),
    );
    finish(has)
}

#[derive(Deserialize)]
struct ClientSecret {
    client_secret: String,
}

fn set_google_client_secret(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ClientSecret = parse(SET_GOOGLE_CLIENT_SECRET, params)?;
    let trimmed = p.client_secret.trim().to_string();
    if trimmed.is_empty() {
        return finish::<()>(Err("client secret is empty".into()));
    }
    finish(write_op(ctx, "set_google_client_secret", |c| {
        db::set_setting(c, CLIENT_SECRET_KEY, &trimmed)
    }))
}

fn has_google_client_secret(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let has = has_setting(
        ctx,
        "has_google_client_secret",
        CLIENT_SECRET_KEY,
        embedded_client_secret().is_some(),
    );
    finish(has)
}

// ─── Display and behaviour preferences ─────────────────────────────────────

/// A boolean setting where only the string "false" turns it off. An absent row is the
/// default (on); a read error is an error, never a silent "on".
fn flag_default_on(ctx: &EngineCtx, op: &'static str, key: &str) -> Result<bool, String> {
    let stored = ctx.read(op, |c| db::get_setting(c, key))?;
    Ok(stored.is_none_or(|v| v != "false"))
}

/// Remote images load by default only when that choice was saved; a profile with no saved choice
/// asks, so opening mail tells the sender nothing.
fn get_image_policy(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let stored = ctx.read("get_image_policy", |c| db::get_setting(c, IMAGE_POLICY_KEY));
    finish(stored.map(|v| v.is_some_and(|v| v == "true")))
}

#[derive(Deserialize)]
struct Show {
    show: bool,
}

fn set_image_policy(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Show = parse(SET_IMAGE_POLICY, params)?;
    finish(write_op(ctx, "set_image_policy", |c| {
        db::set_setting(c, IMAGE_POLICY_KEY, if p.show { "true" } else { "false" })
    }))
}

fn get_block_trackers(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(flag_default_on(
        ctx,
        "get_block_trackers",
        BLOCK_TRACKERS_KEY,
    ))
}

#[derive(Deserialize)]
struct Enabled {
    enabled: bool,
}

fn set_block_trackers(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Enabled = parse(SET_BLOCK_TRACKERS, params)?;
    finish(write_op(ctx, "set_block_trackers", |c| {
        db::set_setting(
            c,
            BLOCK_TRACKERS_KEY,
            if p.enabled { "true" } else { "false" },
        )
    }))
}

fn destructive_enabled(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let on = ctx
        .read("destructive_enabled", |c| {
            db::get_setting(c, safety::DESTRUCTIVE_FLAG)
        })
        .map(|stored| stored.is_some_and(|v| v == "true"));
    finish(on)
}

req!(AccountDisplay {
    display_name: String,
    color: String
});

fn set_account_display(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountDisplay = parse(SET_ACCOUNT_DISPLAY, params)?;
    finish(write_op(ctx, "set_account_display", |c| {
        db::set_account_display(c, &p.account_id, &p.display_name, &p.color)
    }))
}

fn get_signature(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Acct = parse(GET_SIGNATURE, params)?;
    finish(ctx.read("get_signature", |c| {
        Ok(db::get_setting(c, &format!("signature:{}", p.account_id))?.unwrap_or_default())
    }))
}

req!(SignatureText { text: String });

fn set_signature(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SignatureText = parse(SET_SIGNATURE, params)?;
    finish(write_op(ctx, "set_signature", |c| {
        db::set_setting(c, &format!("signature:{}", p.account_id), &p.text)
    }))
}

// ─── Gmail filters ─────────────────────────────────────────────────────────

req!(SenderRef { from_addr: String });

/// Block a sender: a Gmail filter that trashes future mail. ReversibleMutation.
fn block_sender(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SenderRef = parse(BLOCK_SENDER, params)?;
    finish((|| {
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::ReversibleMutation,
            "block_sender",
            &p.account_id,
        )?;
        block_on(crate::filters::create_filter(
            &cid,
            &secret,
            &refresh,
            &p.from_addr,
            &["TRASH"],
            &["INBOX"],
        ))
    })())
}

fn list_filters(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Acct = parse(LIST_FILTERS, params)?;
    finish((|| {
        let (cid, secret, refresh) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::filters::list_filters(&cid, &secret, &refresh))
    })())
}

req!(FilterRef { filter_id: String });

fn delete_filter(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: FilterRef = parse(DELETE_FILTER, params)?;
    finish((|| {
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::SafeMutation,
            "delete_filter",
            &p.account_id,
        )?;
        block_on(crate::filters::delete_filter(
            &cid,
            &secret,
            &refresh,
            &p.filter_id,
        ))
    })())
}

fn filter_skip_inbox(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SenderRef = parse(FILTER_SKIP_INBOX, params)?;
    finish((|| {
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::ReversibleMutation,
            "filter_skip_inbox",
            &p.account_id,
        )?;
        block_on(crate::filters::create_filter(
            &cid,
            &secret,
            &refresh,
            &p.from_addr,
            &[],
            &["INBOX"],
        ))
    })())
}

req!(FilterFull { from: String, to: String, subject: String, query: String, has_attachment: bool, add_labels: Vec<String>, remove_labels: Vec<String> });

fn create_filter_full(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: FilterFull = parse(CREATE_FILTER_FULL, params)?;
    finish((|| {
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::ReversibleMutation,
            "create_filter_full",
            &p.account_id,
        )?;
        block_on(crate::filters::create_filter_full(
            &cid,
            &secret,
            &refresh,
            &p.from,
            &p.to,
            &p.subject,
            &p.query,
            p.has_attachment,
            &p.add_labels,
            &p.remove_labels,
        ))
    })())
}

req!(FilterReplace { filter_id: String, from: String, to: String, subject: String, query: String, has_attachment: bool, add_labels: Vec<String>, remove_labels: Vec<String> });

fn replace_filter(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: FilterReplace = parse(REPLACE_FILTER, params)?;
    finish((|| {
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::ReversibleMutation,
            "replace_filter",
            &p.account_id,
        )?;
        block_on(crate::filters::replace_filter(
            &cid,
            &secret,
            &refresh,
            &p.filter_id,
            crate::filters::FilterEdit {
                from: &p.from,
                to: &p.to,
                subject: &p.subject,
                query: &p.query,
                has_attachment: p.has_attachment,
                add_label_ids: &p.add_labels,
                remove_label_ids: &p.remove_labels,
            },
        ))
    })())
}

// ─── Vacation and forwarding ───────────────────────────────────────────────

fn get_vacation(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Acct = parse(GET_VACATION, params)?;
    finish((|| {
        let (cid, secret, refresh) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::mail_settings::get_vacation(&cid, &secret, &refresh))
    })())
}

req!(VacationUpdate {
    vacation: crate::mail_settings::Vacation
});

fn update_vacation(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: VacationUpdate = parse(UPDATE_VACATION, params)?;
    finish((|| {
        let (cid, secret, refresh) = guard_and_creds(
            ctx,
            MutationClass::SafeMutation,
            "update_vacation",
            &p.account_id,
        )?;
        block_on(crate::mail_settings::update_vacation(
            &cid,
            &secret,
            &refresh,
            &p.vacation,
        ))
    })())
}

fn list_forwarding_addresses(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Acct = parse(LIST_FORWARDING_ADDRESSES, params)?;
    finish((|| {
        let (cid, secret, refresh) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::mail_settings::list_forwarding_addresses(
            &cid, &secret, &refresh,
        ))
    })())
}
