//! Cloudflare Workers `#[event(fetch)]` glue over [`rightkit_vault_sync_server::SyncService`].

use std::collections::BTreeSet;

use rightkit_vault_sync_server::{
    HttpRequest, ServiceConfig, SyncService, DEFAULT_MAX_PUSH_OPS, DEFAULT_STORAGE_CAP_BYTES,
};
use worker::{event, Context, Date, Env, Headers, Method, Request, Response, Result};

use crate::d1_store::D1SyncStore;

fn method_name(method: Method) -> &'static str {
    match method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
        Method::Patch => "PATCH",
        Method::Head => "HEAD",
        Method::Options => "OPTIONS",
        _ => "OTHER",
    }
}

fn build_config(env: &Env) -> ServiceConfig {
    let jwt_secret = env
        .secret("SYNC_JWT_SECRET")
        .map(|s| s.to_string())
        .unwrap_or_default();
    let jwt_secret_previous = env
        .secret("SYNC_JWT_SECRET_PREVIOUS")
        .ok()
        .map(|s| s.to_string());
    let allowed_apps: BTreeSet<String> = env
        .var("ALLOWED_APPS")
        .map(|v| v.to_string())
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let max_push_ops = env
        .var("MAX_SAVE_RECORDS")
        .ok()
        .and_then(|v| v.to_string().trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_PUSH_OPS);
    let storage_cap_bytes = env
        .var("ACCOUNT_STORAGE_CAP_BYTES")
        .ok()
        .and_then(|v| v.to_string().trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_STORAGE_CAP_BYTES);

    let mut cfg = ServiceConfig::new(jwt_secret, allowed_apps);
    cfg.jwt_secret_previous = jwt_secret_previous;
    cfg.max_push_ops = max_push_ops;
    cfg.storage_cap_bytes = storage_cap_bytes;
    cfg
}

#[event(fetch)]
pub async fn fetch(mut req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let db = env.d1("DB_0")?;
    let store = D1SyncStore::new(db);
    let service = SyncService::new(store, build_config(&env));

    let method = method_name(req.method());
    let url = req.url()?;
    let path = url.path().to_owned();
    let query = url.query().map(str::to_owned);
    let authorization = req.headers().get("authorization").ok().flatten();
    let body = if method == "GET" || method == "HEAD" {
        Vec::new()
    } else {
        req.bytes().await?
    };
    let now_ms = i64::try_from(Date::now().as_millis()).unwrap_or(0);

    let resp = service
        .handle_request(HttpRequest {
            method: method.to_owned(),
            path,
            query,
            authorization,
            body,
            now_ms,
        })
        .await;

    let headers = Headers::new();
    for (name, value) in &resp.headers {
        headers.set(name, value)?;
    }
    Ok(Response::from_bytes(resp.body)?
        .with_status(resp.status)
        .with_headers(headers))
}
