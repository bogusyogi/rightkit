//! Cloudflare Workers `#[event(fetch)]` glue over [`rightkit_vault_sync_server::SyncService`].

use futures_util::StreamExt;
#[cfg(feature = "crypto-selftest")]
use rightkit_vault_sync_server::{
    check_strict_ed25519_inputs, ed25519_strict_vectors, Ed25519Verifier,
};
use rightkit_vault_sync_server::{
    HttpResponse, RouteHeaders, ServerError, ServiceConfig, SyncService,
};
#[cfg(feature = "crypto-selftest")]
use serde::Serialize;
use worker::{
    event, Context, Date, Env, Headers, Method, Request, Response, Result, ScheduleContext,
    ScheduledEvent,
};

use crate::d1_store::D1SyncStore;
use crate::r2_store::R2BlobStore;
use crate::webcrypto::WebCryptoEd25519Verifier;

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

fn build_config(env: &Env) -> rightkit_vault_sync_server::Result<ServiceConfig> {
    ServiceConfig::from_env_lookup(|key| match key {
        "SYNC_JWT_SECRET" | "SYNC_JWT_SECRET_PREVIOUS" | "ENROLMENT_CLAIM_SECRET" => {
            env.secret(key).ok().map(|s| s.to_string())
        }
        _ => env.var(key).ok().map(|v| v.to_string()),
    })
}

fn into_worker_response(resp: HttpResponse) -> Result<Response> {
    let headers = Headers::new();
    for (name, value) in &resp.headers {
        headers.set(name, value)?;
    }
    let base = if resp.status == 204 && resp.body.is_empty() {
        Response::empty()?
    } else {
        Response::from_bytes(resp.body)?
    };
    Ok(base.with_status(resp.status).with_headers(headers))
}

#[cfg(feature = "crypto-selftest")]
#[derive(Serialize)]
struct SelfTestVectorOutcome {
    name: &'static str,
    expected: bool,
    actual: Option<bool>,
    precheck: bool,
    passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[cfg(feature = "crypto-selftest")]
#[derive(Serialize)]
struct SelfTestResponse {
    ok: bool,
    passed: usize,
    total: usize,
    results: Vec<SelfTestVectorOutcome>,
}

#[cfg(feature = "crypto-selftest")]
async fn run_ed25519_selftest() -> Result<Response> {
    let verifier = WebCryptoEd25519Verifier::new();
    let vectors = ed25519_strict_vectors();
    let total = vectors.len();
    let mut passed = 0usize;
    let mut results = Vec::with_capacity(total);

    for v in vectors {
        let precheck = check_strict_ed25519_inputs(&v.pub_key, &v.signature);
        match verifier
            .verify_strict(&v.pub_key, &v.message, &v.signature)
            .await
        {
            Ok(actual) => {
                let ok = actual == v.expected_valid && precheck == v.expected_precheck;
                if ok {
                    passed = passed.saturating_add(1);
                }
                results.push(SelfTestVectorOutcome {
                    name: v.name,
                    expected: v.expected_valid,
                    actual: Some(actual),
                    precheck,
                    passed: ok,
                    error: None,
                });
            }
            Err(err) => {
                results.push(SelfTestVectorOutcome {
                    name: v.name,
                    expected: v.expected_valid,
                    actual: None,
                    precheck,
                    passed: false,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    let ok = passed == total;
    let payload = SelfTestResponse {
        ok,
        passed,
        total,
        results,
    };
    let body = serde_json::to_vec(&payload)
        .unwrap_or_else(|_| br#"{"ok":false,"passed":0,"total":0,"results":[]}"#.to_vec());
    let headers = Headers::new();
    headers.set("content-type", "application/json; charset=utf-8")?;
    headers.set("cache-control", "no-store")?;
    Ok(Response::from_bytes(body)?
        .with_status(if ok { 200 } else { 500 })
        .with_headers(headers))
}

async fn read_bounded_body(
    req: &mut Request,
    max_bytes: usize,
) -> rightkit_vault_sync_server::Result<Vec<u8>> {
    let max_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if let Ok(Some(raw_len)) = req.headers().get("content-length") {
        if let Ok(declared) = raw_len.trim().parse::<u64>() {
            if declared > max_u64 {
                return Err(ServerError::Refused {
                    status: 413,
                    code: "body_too_large",
                    message: "request body too large",
                });
            }
        }
    }

    let mut stream = match req.stream() {
        Ok(s) => s,
        Err(_) => return Ok(Vec::new()),
    };

    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| ServerError::Storage(e.to_string()))?;
        if body.len().saturating_add(bytes.len()) > max_bytes {
            return Err(ServerError::Refused {
                status: 413,
                code: "body_too_large",
                message: "request body too large",
            });
        }
        body.extend_from_slice(&bytes);
    }
    Ok(body)
}

#[event(fetch)]
pub async fn fetch(mut req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let method = method_name(req.method());
    let url = req.url()?;
    let path = url.path().to_owned();
    let query = url.query().map(str::to_owned);
    let origin = url.origin().ascii_serialization();

    #[cfg(feature = "crypto-selftest")]
    if method == "GET"
        && path.trim_end_matches('/') == "/__selftest/ed25519"
        && env
            .var("ENABLE_CRYPTO_SELFTEST")
            .ok()
            .is_some_and(|v| v.to_string().trim() == "1")
    {
        return run_ed25519_selftest().await;
    }

    let config = match build_config(&env) {
        Ok(cfg) => cfg,
        Err(err) => return into_worker_response(HttpResponse::from_error(&err)),
    };
    let db = env.d1("DB_0")?;
    let store = D1SyncStore::new(db);
    let blobs = R2BlobStore::new(env.bucket("BLOBS").ok());
    let service =
        SyncService::with_verifier_and_blobs(store, config, WebCryptoEd25519Verifier::new(), blobs);

    let origin_header = req.headers().get("origin").ok().flatten();
    let cors = service.cors_plan(&path, &origin, origin_header.as_deref());
    if let Some(early) = service.preflight_response(method, &cors) {
        return into_worker_response(early);
    }

    let authorization = req.headers().get("authorization").ok().flatten();
    let client_ip = req.headers().get("cf-connecting-ip").ok().flatten();
    let x_rightkit_confirm = req.headers().get("x-rightkit-confirm").ok().flatten();
    let x_rightkit_sha256 = req.headers().get("x-rightkit-sha256").ok().flatten();
    let content_length = req.headers().get("content-length").ok().flatten();
    let now_ms = i64::try_from(Date::now().as_millis()).unwrap_or(0);

    // Authenticate, validate headers, throttle, and admit BEFORE reading any request body.
    let mut resp = match service
        .admit_route_with_headers(
            method,
            &path,
            RouteHeaders {
                authorization: authorization.as_deref(),
                client_ip: client_ip.as_deref(),
                x_rightkit_confirm: x_rightkit_confirm.as_deref(),
                x_rightkit_sha256: x_rightkit_sha256.as_deref(),
                content_length: content_length.as_deref(),
            },
            now_ms,
        )
        .await
    {
        Ok(admitted) => {
            let cap = admitted.max_body_bytes();
            let body_res = if cap == 0 {
                Ok(Vec::new())
            } else {
                read_bounded_body(&mut req, cap).await
            };
            match body_res {
                Ok(body) => match service
                    .execute_route(admitted, query.as_deref(), &origin, &body, now_ms)
                    .await
                {
                    Ok(resp) => resp,
                    Err(err) => HttpResponse::from_error(&err),
                },
                Err(err) => HttpResponse::from_error(&err),
            }
        }
        Err(err) => HttpResponse::from_error(&err),
    };

    service.apply_cors(&mut resp, &cors);
    into_worker_response(resp)
}

#[event(scheduled)]
pub async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    let Ok(config) = build_config(&env) else {
        return;
    };
    let Ok(db) = env.d1("DB_0") else {
        return;
    };
    let store = D1SyncStore::new(db);
    let blobs = R2BlobStore::new(env.bucket("BLOBS").ok());
    let service =
        SyncService::with_verifier_and_blobs(store, config, WebCryptoEd25519Verifier::new(), blobs);
    let now_ms = i64::try_from(Date::now().as_millis()).unwrap_or(0);
    let _ = service.prune_housekeeping(now_ms).await;
}
