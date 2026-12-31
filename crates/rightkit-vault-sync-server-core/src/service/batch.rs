//! `POST /v2/sync/batch`: the calls of one sync pass in one request, so that a pass waits for the network once or
//! twice and not once per call. Each call goes through its own route's admission and answers exactly what that route
//! answers alone; the batch adds no permission and changes no answer.
use super::*;

/// The calls of one pass, with room.
const MAX_CALLS: usize = 8;
/// Answers beyond this are left out, and the client asks for those alone. A single page is bounded below it.
const MAX_ANSWER_BYTES: usize = 6 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    calls: Vec<Call>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    /// The path with its query, such as `/v2/sync/log?after=4`.
    path: String,
    /// The body of a POST; a GET has none.
    #[serde(default)]
    post: Option<serde_json::Value>,
}

/// What a batch may carry. Everything else is asked for alone.
fn carried(route: &AdmittedRoute, post: bool) -> bool {
    match route {
        AdmittedRoute::PushLog { .. } | AdmittedRoute::PutCheckpoint { .. } => post,
        AdmittedRoute::ListRoster { .. }
        | AdmittedRoute::ListCheckpoints { .. }
        | AdmittedRoute::PullLog { .. }
        | AdmittedRoute::ZoneChanges { .. }
        | AdmittedRoute::AuthHeader { .. } => !post,
        _ => false,
    }
}

/// Whether the path may be admitted at all: admission spends rate and throttle counts, so another route is turned away
/// before it.
fn known(path: &str, post: bool) -> bool {
    let path = path.trim_end_matches('/');
    if post {
        return matches!(path, "/v2/sync/log/push" | "/v2/sync/checkpoints");
    }
    matches!(
        path,
        "/v2/sync/roster" | "/v2/sync/log" | "/v2/sync/checkpoints" | "/v2/auth/header"
    ) || path
        .strip_prefix("/v1/sync/zones/")
        .and_then(|rest| rest.strip_suffix("/changes"))
        .is_some_and(|zone| !zone.contains('/'))
}

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    pub(super) async fn push_log_body(
        &self,
        scope: &Scope,
        erase_cutoff_ms: i64,
        body: &[u8],
        now_ms: i64,
    ) -> Result<HttpResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(ops) = raw_body
            .as_object()
            .and_then(|obj| obj.get("ops"))
            .and_then(serde_json::Value::as_array)
        else {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "body must be {\"ops\": [...]}",
            ));
        };
        let write = self
            .push_raw_ops_with_cutoff(scope, ops, erase_cutoff_ms, now_ms)
            .await?;
        Ok(HttpResponse::json(200, &write, &[]))
    }

    pub(super) async fn pull_log_query(
        &self,
        scope: &Scope,
        caller_device: Option<&DeviceId>,
        query: Option<&str>,
    ) -> Result<HttpResponse> {
        let params = parse_query(query)?;
        let after = parse_after(params.get("after").map(String::as_str))?;
        let limit = parse_limit(params.get("limit").map(String::as_str))?;
        let device = parse_device(params.get("device").map(String::as_str))?;
        let accepts_compacted = params.get("compacted").is_some_and(|v| v == "1");
        if accepts_compacted {
            if let Some(caller_device) = caller_device {
                self.store.record_log_reader(scope, caller_device).await?;
            }
        }
        let page = self.pull_log(scope, after, limit, device.as_ref()).await?;
        if !accepts_compacted
            && page
                .ops
                .iter()
                .any(|o| o.op.kind == OpKind::Put && o.op.ciphertext.is_empty())
        {
            return Err(ServerError::refused(
                409,
                "client_too_old",
                "this log has been compacted; update the app",
            ));
        }
        Ok(HttpResponse::json(200, &page, &[]))
    }

    async fn one_call(
        &self,
        call: &Call,
        authorization: &str,
        origin: &str,
        now_ms: i64,
    ) -> Result<HttpResponse> {
        let (path, query) = match call.path.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (call.path.as_str(), None),
        };
        let post = call.post.is_some();
        let not_here = || ServerError::refused(404, "not_found", "not a call of a batch");
        if !known(path, post) {
            return Err(not_here());
        }
        let method = if post { "POST" } else { "GET" };
        let admitted = self
            .admit_route(method, path, Some(authorization), None, now_ms)
            .await?;
        if !carried(&admitted, post) {
            return Err(not_here());
        }
        let body = match &call.post {
            Some(value) => serde_json::to_vec(value)
                .map_err(|_| ServerError::refused(400, "bad_json", "a call is not valid JSON"))?,
            None => Vec::new(),
        };
        if post && body.len() > admitted.max_body_bytes() {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "request body too large",
            ));
        }
        match admitted {
            AdmittedRoute::PushLog {
                scope,
                erase_cutoff_ms,
            } => {
                self.push_log_body(&scope, erase_cutoff_ms, &body, now_ms)
                    .await
            }
            AdmittedRoute::PutCheckpoint {
                scope,
                erase_cutoff_ms,
            } => {
                let res = self
                    .put_checkpoint_body(&scope, erase_cutoff_ms, &body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ListRoster { scope } => {
                let params = parse_query(query)?;
                let after = parse_after(params.get("after").map(String::as_str))?;
                let limit = parse_limit(params.get("limit").map(String::as_str))?;
                let page = self.list_roster(&scope, after, limit).await?;
                Ok(HttpResponse::json(200, &page, &[]))
            }
            AdmittedRoute::ListCheckpoints { scope } => {
                let res = self.list_checkpoints(&scope).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PullLog { scope, device } => {
                self.pull_log_query(&scope, device.as_ref(), query).await
            }
            AdmittedRoute::ZoneChanges { scope, zone } => {
                let res = self.fetch_zone_changes(&scope, &zone, query).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::AuthHeader { reader } => {
                let res = self.auth_header(origin, &reader, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            _ => Err(not_here()),
        }
    }

    /// Writes run one after another, in order and before every read that follows them; reads run together. A write that
    /// is refused ends the batch: what follows was asked for on the strength of it.
    pub(super) async fn run_batch(
        &self,
        authorization: &str,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<HttpResponse> {
        let batch: Batch = serde_json::from_slice(body).map_err(|_| {
            ServerError::refused(400, "bad_batch", "body must be {\"calls\": [{\"path\"}]}")
        })?;
        if batch.calls.is_empty() || batch.calls.len() > MAX_CALLS {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "a batch holds 1 to 8 calls",
            ));
        }
        let mut answers: Vec<Option<HttpResponse>> = Vec::with_capacity(batch.calls.len());
        let mut left = batch.calls.as_slice();
        while let Some(first) = left.first() {
            let reads = left.iter().take_while(|c| c.post.is_none()).count();
            let take = reads.max(1);
            let (now, later) = left.split_at(take.min(left.len()));
            left = later;
            if first.post.is_some() {
                let answer = answer_of(self.one_call(first, authorization, origin, now_ms).await);
                let refused = answer.status >= 300;
                answers.push(Some(answer));
                if refused {
                    answers.extend(later.iter().map(|_| None));
                    break;
                }
            } else {
                let asked = now
                    .iter()
                    .map(|call| self.one_call(call, authorization, origin, now_ms));
                answers.extend(
                    futures_util::future::join_all(asked)
                        .await
                        .into_iter()
                        .map(|result| Some(answer_of(result))),
                );
            }
        }
        Ok(joined(&answers))
    }
}

fn answer_of(result: Result<HttpResponse>) -> HttpResponse {
    result.unwrap_or_else(|err| HttpResponse::from_error(&err))
}

/// `{"answers":[{"status":200,"body":{...}},null]}`. `null` was not run or did not fit.
fn joined(answers: &[Option<HttpResponse>]) -> HttpResponse {
    let mut out = br#"{"answers":["#.to_vec();
    for (index, answer) in answers.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        match answer {
            Some(answer) if out.len().saturating_add(answer.body.len()) <= MAX_ANSWER_BYTES => {
                out.extend_from_slice(
                    format!(r#"{{"status":{},"body":"#, answer.status).as_bytes(),
                );
                out.extend_from_slice(&answer.body);
                out.push(b'}');
            }
            _ => out.extend_from_slice(b"null"),
        }
    }
    out.extend_from_slice(b"]}");
    let mut response = HttpResponse::json(200, &(), &[]);
    response.body = out;
    response
}
