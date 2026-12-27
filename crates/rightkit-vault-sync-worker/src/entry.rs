//! Cloudflare Workers `#[event(fetch)]` glue over [`rightkit_vault_sync_server::SyncService`].

use futures_util::StreamExt;
use rightkit_vault_sync_server::{
    AdmittedRoute, HttpResponse, ServerError, ServiceConfig, SyncService, MAX_BODY_BYTES,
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

fn build_config(env: &Env) -> rightkit_vault_sync_server::Result<ServiceConfig> {
    ServiceConfig::from_env_lookup(|key| match key {
        "SYNC_JWT_SECRET" | "SYNC_JWT_SECRET_PREVIOUS" => {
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
    Ok(Response::from_bytes(resp.body)?
        .with_status(resp.status)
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
    let config = match build_config(&env) {
        Ok(cfg) => cfg,
        Err(err) => return into_worker_response(HttpResponse::from_error(&err)),
    };
    let db = env.d1("DB_0")?;
    let store = D1SyncStore::new(db);
    let service = SyncService::new(store, config);

    let method = method_name(req.method());
    let url = req.url()?;
    let path = url.path().to_owned();
    let query = url.query().map(str::to_owned);
    let authorization = req.headers().get("authorization").ok().flatten();
    let now_ms = i64::try_from(Date::now().as_millis()).unwrap_or(0);

    // Authenticate and admit BEFORE reading any request body.
    let admitted = match service
        .admit_route(method, &path, authorization.as_deref(), now_ms)
        .await
    {
        Ok(route) => route,
        Err(err) => return into_worker_response(HttpResponse::from_error(&err)),
    };

    let body = match &admitted {
        AdmittedRoute::PushLog { .. } => match read_bounded_body(&mut req, MAX_BODY_BYTES).await {
            Ok(bytes) => bytes,
            Err(err) => return into_worker_response(HttpResponse::from_error(&err)),
        },
        AdmittedRoute::Health | AdmittedRoute::PullLog { .. } => Vec::new(),
    };

    let resp = match service
        .execute_route(admitted, query.as_deref(), &body, now_ms)
        .await
    {
        Ok(resp) => resp,
        Err(err) => HttpResponse::from_error(&err),
    };

    into_worker_response(resp)
}
