//! Cloudflare Workers `#[event(fetch)]` and `#[event(scheduled)]` glue over
//! [`rightkit_vault_sync_server::SyncService`].

use std::cell::RefCell;

use futures_util::StreamExt;
use rightkit_vault_sync_server::{
    apply_cors_headers, encode_hash_hex, eval_cors_plan, live_answer, live_name, parse_web_origins,
    worth_telling, AdmittedRoute, CorsPlan, HttpResponse, RouteHeaders, ServerError, ServiceConfig,
    SyncService, SyncStore,
};
#[cfg(feature = "crypto-selftest")]
use rightkit_vault_sync_server::{
    check_strict_ed25519_inputs, ed25519_strict_vectors, Ed25519Verifier,
};
#[cfg(feature = "crypto-selftest")]
use serde::Serialize;
use worker::{
    console_error, event, Context, Data, Date, Env, Headers, Method, Request, Response, Result,
    ScheduleContext, ScheduledEvent,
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

thread_local! {
    static CACHED_JWT_SECRET: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// For single-owner deployments: ensure D1 migrations have run once on this isolate and, when
/// `SYNC_JWT_SECRET` is not set as an env secret, generate/load and cache the signing secret for
/// the life of the isolate. Multi-tenant deployments keep their own migration workflow untouched.
async fn bootstrap_store_and_config(
    store: &D1SyncStore,
    config: &mut ServiceConfig,
    now_ms: i64,
) -> rightkit_vault_sync_server::Result<()> {
    if !config.single_owner {
        return Ok(());
    }
    store.ensure_migrated(now_ms).await?;
    if config.jwt_secret.is_empty() {
        if let Some(cached) = CACHED_JWT_SECRET.with(|cell| cell.borrow().clone()) {
            config.jwt_secret = cached;
            return Ok(());
        }
        let mut entropy = [0u8; 32];
        getrandom::fill(&mut entropy).map_err(|_| {
            ServerError::Storage("failed to generate deployment signing secret".to_owned())
        })?;
        let candidate = encode_hash_hex(&entropy);
        let secret = store.load_or_create_jwt_secret(&candidate, now_ms).await?;
        CACHED_JWT_SECRET.with(|cell| {
            *cell.borrow_mut() = Some(secret.clone());
        });
        config.jwt_secret = secret;
    }
    Ok(())
}

/// Evaluate CORS headers directly from `env` before `build_config` so config errors on `/v2/`
/// still carry strict `Access-Control-Allow-Origin` and `Vary: Origin` headers.
fn cors_plan_from_env(
    env: &Env,
    path: &str,
    api_origin: &str,
    request_origin: Option<&str>,
) -> CorsPlan {
    let mode = env.var("DEPLOYMENT_MODE").ok().map(|v| v.to_string());
    // Treat any non-multi-tenant / unrecognized mode as strict single-owner fail-closed.
    let single_owner = !matches!(
        mode.as_deref().map(str::trim),
        None | Some("") | Some("multi-tenant")
    );
    let raw_origins = env.var("WEB_ORIGINS").ok().map(|v| v.to_string());
    let allowed = parse_web_origins(raw_origins.as_deref(), single_owner);
    eval_cors_plan(&allowed, path, api_origin, request_origin)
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
pub async fn fetch(mut req: Request, env: Env, ctx: Context) -> Result<Response> {
    let method = method_name(req.method());
    let url = req.url()?;
    let path = url.path().to_owned();
    let query = url.query().map(str::to_owned);
    let origin = url.origin().ascii_serialization();
    let origin_header = req.headers().get("origin").ok().flatten();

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

    let mut config = match build_config(&env) {
        Ok(cfg) => cfg,
        Err(err) => {
            let fallback_cors = cors_plan_from_env(&env, &path, &origin, origin_header.as_deref());
            let mut resp = HttpResponse::from_error(&err);
            apply_cors_headers(&mut resp, &fallback_cors);
            return into_worker_response(resp);
        }
    };
    let db = env.d1("DB_0")?;
    let store = D1SyncStore::new(db);
    let now_ms = i64::try_from(Date::now().as_millis()).unwrap_or(0);
    if let Err(err) = bootstrap_store_and_config(&store, &mut config, now_ms).await {
        let fallback_cors = cors_plan_from_env(&env, &path, &origin, origin_header.as_deref());
        let mut resp = HttpResponse::from_error(&err);
        apply_cors_headers(&mut resp, &fallback_cors);
        return into_worker_response(resp);
    }
    let blobs = R2BlobStore::new(env.bucket("BLOBS").ok());
    let service =
        SyncService::with_verifier_and_blobs(store, config, WebCryptoEd25519Verifier::new(), blobs);

    let cors = service.cors_plan(&path, &origin, origin_header.as_deref());
    if let Some(early) = service.preflight_response(method, &cors) {
        return into_worker_response(early);
    }

    let authorization = req.headers().get("authorization").ok().flatten();
    let client_ip = req.headers().get("cf-connecting-ip").ok().flatten();
    let x_rightkit_confirm = req.headers().get("x-rightkit-confirm").ok().flatten();
    let x_rightkit_sha256 = req.headers().get("x-rightkit-sha256").ok().flatten();
    let content_length = req.headers().get("content-length").ok().flatten();

    // Authenticate, validate headers, throttle, and admit BEFORE reading any request body.
    let admitted = match service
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
        Ok(admitted) => admitted,
        Err(err) => {
            let mut resp = HttpResponse::from_error(&err);
            service.apply_cors(&mut resp, &cors);
            return into_worker_response(resp);
        }
    };

    if let AdmittedRoute::Live { ref scope } = admitted {
        let held = query.as_deref().and_then(|q| q.strip_prefix("mark="));
        let mut resp = match crate::live::wait(&env, &live_name(scope), held).await {
            Some(Ok(mark)) => live_answer(&mark),
            Some(Err(err)) => HttpResponse::from_error(&ServerError::Storage(err.to_string())),
            None => HttpResponse::from_error(&ServerError::Refused {
                status: 404,
                code: "not_found",
                message: "unknown route",
            }),
        };
        service.apply_cors(&mut resp, &cors);
        return into_worker_response(resp);
    }

    // Zero-copy streaming download from R2 (`GET /v2/files/{id}`).
    if let AdmittedRoute::GetFile { ref scope, ref id } = admitted {
        let key =
            SyncService::<D1SyncStore, WebCryptoEd25519Verifier, R2BlobStore>::file_key(scope, id);
        if let Err(err) = service.check_file_live(scope, id, now_ms).await {
            let mut resp = HttpResponse::from_error(&err);
            service.apply_cors(&mut resp, &cors);
            return into_worker_response(resp);
        }
        match service.blobs().get_stream(&key).await {
            Ok(Some((size, stream_body))) => {
                let headers = Headers::new();
                headers.set("content-type", "application/octet-stream")?;
                headers.set("content-length", &size.to_string())?;
                headers.set("cache-control", "no-store")?;
                headers.set("x-content-type-options", "nosniff")?;
                if let Some(allowed) = cors.allow_origin.as_deref() {
                    headers.set("access-control-allow-origin", allowed)?;
                    headers.set("vary", "Origin")?;
                } else if cors.vary_origin {
                    headers.set("vary", "Origin")?;
                }
                return Ok(Response::from_body(stream_body)?
                    .with_status(200)
                    .with_headers(headers));
            }
            Ok(None) => {
                let mut resp = HttpResponse::from_error(&ServerError::Refused {
                    status: 404,
                    code: "file_missing",
                    message: "no such file",
                });
                service.apply_cors(&mut resp, &cors);
                return into_worker_response(resp);
            }
            Err(err) => {
                let mut resp = HttpResponse::from_error(&err);
                service.apply_cors(&mut resp, &cors);
                return into_worker_response(resp);
            }
        }
    }

    // Zero-copy streaming upload to R2 (`POST /v2/files/{id}`) — never buffers 50 MiB in WASM RAM.
    if matches!(admitted, AdmittedRoute::PutFile { .. }) {
        let mut resp = match req.inner().body() {
            Some(stream) => match service
                .execute_route_with_blob_source(
                    admitted,
                    query.as_deref(),
                    &origin,
                    &[],
                    Some(Data::ReadableStream(stream)),
                    now_ms,
                )
                .await
            {
                Ok(resp) => resp,
                Err(err) => HttpResponse::from_error(&err),
            },
            None => HttpResponse::from_error(&ServerError::Refused {
                status: 400,
                code: "bad_request",
                message: "file upload requires a request body",
            }),
        };
        service.apply_cors(&mut resp, &cors);
        return into_worker_response(resp);
    }

    let cap = admitted.max_body_bytes();
    let body_res = if cap == 0 {
        Ok(Vec::new())
    } else {
        read_bounded_body(&mut req, cap).await
    };
    let changes = body_res
        .as_ref()
        .ok()
        .and_then(|body| admitted.changes(body));
    let mut resp = match body_res {
        Ok(body) => match service
            .execute_route_with_blob_source(
                admitted,
                query.as_deref(),
                &origin,
                &body,
                None,
                now_ms,
            )
            .await
        {
            Ok(resp) => resp,
            Err(err) => HttpResponse::from_error(&err),
        },
        Err(err) => HttpResponse::from_error(&err),
    };
    // After the answer, so that telling the others costs the writer nothing.
    if let Some(name) = changes.filter(|_| worth_telling(&resp)) {
        ctx.wait_until(crate::live::changed(env, name));
    }

    service.apply_cors(&mut resp, &cors);
    into_worker_response(resp)
}

#[event(scheduled)]
pub async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    let mut config = match build_config(&env) {
        Ok(cfg) => cfg,
        Err(err) => {
            console_error!(
                "rightkit-vault-sync-worker scheduled housekeeping skipped: config_error ({})",
                err.log_class()
            );
            return;
        }
    };
    let db = match env.d1("DB_0") {
        Ok(db) => db,
        Err(_) => {
            console_error!(
                "rightkit-vault-sync-worker scheduled housekeeping skipped: missing_d1_binding"
            );
            return;
        }
    };
    let store = D1SyncStore::new(db);
    let now_ms = i64::try_from(Date::now().as_millis()).unwrap_or(0);
    if let Err(err) = bootstrap_store_and_config(&store, &mut config, now_ms).await {
        console_error!(
            "rightkit-vault-sync-worker scheduled housekeeping skipped: bootstrap_error ({})",
            err.log_class()
        );
        return;
    }
    let blobs = R2BlobStore::new(env.bucket("BLOBS").ok());
    let service =
        SyncService::with_verifier_and_blobs(store, config, WebCryptoEd25519Verifier::new(), blobs);
    if let Err(err) = service.run_scheduled(now_ms).await {
        console_error!(
            "rightkit-vault-sync-worker scheduled housekeeping failed: {}",
            err.log_class()
        );
    }
}
