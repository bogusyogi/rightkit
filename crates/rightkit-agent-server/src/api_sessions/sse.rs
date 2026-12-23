use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Json,
    },
};
use std::convert::Infallible;

use rightkit_agent_engine_core::conduit::{seq_of, ConduitReceive, ConduitReplay};
use rightkit_agent_engine_protocol::ProtocolEvent;

use crate::api::{kind_matches, now_iso, AfterQuery, DaemonState};

/// Terminal signal that the client's cursor fell outside contiguous conduit
/// coverage. Reuses the existing `streamResyncRequired` kind so client-side
/// terminal detection recognises it unchanged; the driver must resync from
/// durable session state before reconnecting.
fn resync_event(
    session_id: &str,
    after_seq: i64,
    oldest_available_seq: i64,
    high_water: i64,
) -> ProtocolEvent {
    ProtocolEvent::StreamResyncRequired {
        session_id: session_id.to_string(),
        // One past the highest seq the client can ever have observed: the
        // cursor names a gap, not an event the conduit allocated.
        seq: high_water.saturating_add(1),
        created_at: now_iso(),
        after_seq,
        oldest_available_seq,
        high_water_mark: high_water,
    }
}

/// Translate a replay outcome into the terminal resync signal, or `None`
/// when contiguous replay exists and no signal is owed.
fn replay_resync_event(session_id: &str, replay: &ConduitReplay) -> Option<ProtocolEvent> {
    match replay {
        ConduitReplay::Events(_) => None,
        ConduitReplay::ResyncRequired {
            after_seq,
            oldest_available_seq,
            high_water_mark,
        } => Some(resync_event(
            session_id,
            *after_seq,
            *oldest_available_seq,
            *high_water_mark,
        )),
    }
}

pub(crate) async fn get_events_sse(
    State(state): State<DaemonState>,
    Path(id): Path<String>,
    Query(q): Query<AfterQuery>,
    headers: HeaderMap,
) -> axum::response::Response {
    let Some(live) = state.get_session(&id) else {
        if !crate::auth::strict_owner_auth() {
            // Off: the bare 404 of before.
            return StatusCode::NOT_FOUND.into_response();
        }
        return not_live_stream_answer(&state, &id).await.into_response();
    };
    // A negative cursor means "from the start", as `/events/replay` already treats it.
    // A standard SSE client reconnects with `Last-Event-ID` (the `id:` of the last frame it
    // read, which is that event's seq) on the URL it first opened; the later cursor wins.
    let after = clamp_cursor(q.after).max(last_event_id(&headers));

    // Subscribe FIRST so any event that arrives between this call and
    // our history replay is captured by the live subscription. Without
    // this ordering an SSE reconnect with a `lastSeq` cursor loses every
    // event the conductor publishes while the history query runs.
    let mut sub = live.conduit.subscribe_human();
    let session_id = live.id.clone();
    let replay = live.conduit.replay_after(after);

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(128);

    tokio::spawn(async move {
        // Replay buffered events first. Anything with seq <= high_water
        // is already in the live subscription's tail — replay_after
        // returns events strictly greater than `q.after`, so there is no
        // overlap by construction (q.after < high_water when the client
        // is reconnecting with a real cursor; q.after >= high_water when
        // the client is up to date and `history` is empty).
        let history = match replay {
            ConduitReplay::Events(events) => events,
            // The cursor predates contiguous ring coverage: a silent empty
            // replay would drop every event in the gap, so name the gap and
            // close the stream instead.
            resync @ ConduitReplay::ResyncRequired { .. } => {
                let event = replay_resync_event(&session_id, &resync)
                    .expect("ResyncRequired replay always produces a resync signal");
                if let Some(data) = frame_data(&event) {
                    // No `id:` on a control signal: its seq is not a cursor.
                    let _ = tx.send(Ok(Event::default().data(data))).await;
                }
                return;
            }
        };
        // CR-02/CR-03: the highest seq actually handed to this subscriber
        // so far. Starts at the client's request cursor and only advances
        // past a replayed/live event once it has genuinely been accounted
        // for (sent, or filtered by kind — either way the client has
        // "seen" that seq pass by and must never be replayed again).
        //
        // This single counter does double duty:
        //   - CR-02: the live broadcast receiver was subscribed *before*
        //     replay ran (so a same-race-window publish is never lost),
        //     which means it may still be holding a queued copy of an
        //     event replay already delivered from the ring. Any live event
        //     with seq <= last_delivered_seq is that duplicate and is
        //     dropped rather than sent twice.
        //   - CR-03: a lag resync must be derived from the last seq this
        //     subscriber actually observed, not from the original request
        //     cursor `q.after` — after many live events have already
        //     flowed, deriving from `q.after` would force an unnecessarily
        //     old (and, combined with CR-02's filter, duplicate-prone)
        //     catch-up point.
        let mut last_delivered_seq = after;
        for event in history {
            let seq = seq_of(&event);
            // A frame that cannot be serialized ends the stream: the client reconnects from its
            // cursor. An empty `data:` frame would be applied as an event and lose this one.
            let Some(data) = frame_data(&event) else {
                return;
            };
            if !kind_matches(&data, &q.kind) {
                last_delivered_seq = last_delivered_seq.max(seq);
                continue;
            }
            if tx
                .send(Ok(Event::default().id(seq.to_string()).data(data)))
                .await
                .is_err()
            {
                return;
            }
            last_delivered_seq = last_delivered_seq.max(seq);
        }
        // Then stream live events as they arrive.
        loop {
            // A disconnected client drops `rx`; without watching `tx.closed()`
            // this task parks in `recv()` until the next publish, keeping its
            // human-subscriber guard (the session reads as attended and is never
            // idle-evicted) and its `live` session handle alive. `recv` is
            // cancel-safe (tokio broadcast).
            let received = tokio::select! {
                _ = tx.closed() => return,
                received = sub.recv() => received,
            };
            let event = match received {
                ConduitReceive::Event(event) => event,
                // The client's cursor is stale: name the gap with the same
                // terminal resync signal so it can resync from durable
                // history instead of inferring lag from a bare close.
                ConduitReceive::Lagged { .. } => {
                    let event = match live.conduit.replay_after(last_delivered_seq) {
                        ConduitReplay::ResyncRequired {
                            after_seq,
                            oldest_available_seq,
                            high_water_mark,
                        } => resync_event(
                            &session_id,
                            after_seq,
                            oldest_available_seq,
                            high_water_mark,
                        ),
                        // The ring still covers the cursor, but the live
                        // broadcast dropped events, so contiguous delivery
                        // is broken either way: point the driver at the
                        // ring's oldest retained seq and close.
                        ConduitReplay::Events(events) => {
                            let high_water = live.conduit.current_high_water();
                            let oldest_available_seq = events
                                .first()
                                .map(seq_of)
                                .unwrap_or_else(|| high_water.saturating_add(1));
                            resync_event(
                                &session_id,
                                last_delivered_seq,
                                oldest_available_seq,
                                high_water,
                            )
                        }
                    };
                    if let Some(data) = frame_data(&event) {
                        let _ = tx.send(Ok(Event::default().data(data))).await;
                    }
                    return;
                }
                ConduitReceive::Closed => return,
            };
            let seq = seq_of(&event);
            // EVT-002: live projections are anchored to (not numbered in) the
            // durable seq space and are never replayed, so they neither dedup
            // against nor advance the durable cursor.
            let durable = event.is_durable_fact();
            // CR-02: drop a live event replay already delivered (see the
            // comment on `last_delivered_seq` above).
            if durable && seq <= last_delivered_seq {
                continue;
            }
            let Some(data) = frame_data(&event) else {
                return;
            };
            if !kind_matches(&data, &q.kind) {
                if durable {
                    last_delivered_seq = last_delivered_seq.max(seq);
                }
                continue;
            }
            // Only a durable event is a cursor; a live projection carries no `id:`.
            let frame = if durable {
                Event::default().id(seq.to_string()).data(data)
            } else {
                Event::default().data(data)
            };
            if tx.send(Ok(frame)).await.is_err() {
                return;
            }
            if durable {
                last_delivered_seq = last_delivered_seq.max(seq);
            }
        }
    });

    let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}
/// The answer for a stream request on a session that is not live in memory (idle eviction or a
/// restart; client API D14). Still `404`, now with a typed body so a client can tell "resume it"
/// from "it never existed" instead of retrying an empty answer: `session_not_live` names the
/// session and the route that loads it (`durable` is `true`); `session_not_found` is a session
/// with no stored history. A storage fault answers `500 history_catch_up_failed`, as the replay
/// route does.
async fn not_live_stream_answer(
    state: &DaemonState,
    id: &str,
) -> (StatusCode, Json<serde_json::Value>) {
    // The session error envelope (`error.v1`), plus the fields a stream client acts on.
    let body = |code: &str, detail: &str, durable: bool| {
        let mut body = serde_json::json!({
            "schemaVersion": crate::host_identity::schema("error.v1"),
            "code": code,
            "error": code,
            "detail": detail,
            "correlationId": rightkit_agent_engine_protocol::uuid_v7(),
            "retryable": false,
            "effectState": "none",
            "remediation": serde_json::Value::Null,
            "sessionId": id,
            "durable": durable,
        });
        if durable {
            body["resume"] = serde_json::Value::String(format!(
                "/sessions/{}/resume",
                rightkit_http::percent_encode_component(id)
            ));
        }
        Json(body)
    };
    match session_has_durable_history(state, id).await {
        Ok(true) => (
            StatusCode::NOT_FOUND,
            body(
                "session_not_live",
                "the session is stored but not live; resume it, then open the stream",
                true,
            ),
        ),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            body("session_not_found", "no such session", false),
        ),
        Err(detail) => history_catch_up_error(id, detail),
    }
}

/// The JSON of one stream frame, or `None` when it cannot be serialized (the caller closes the stream).
fn frame_data<T: serde::Serialize>(event: &T) -> Option<String> {
    serde_json::to_string(event).ok()
}

/// The cursor a reconnecting SSE client names in `Last-Event-ID` (0 when absent or not a number).
fn last_event_id(headers: &HeaderMap) -> i64 {
    headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(0)
        .max(0)
}

/// A negative `after` is read as 0 (client API R14).
fn clamp_cursor(after: i64) -> i64 {
    after.max(0)
}

/// Rows returned when a scrollback request names no explicit limit.
///
/// Sized to comfortably fill a tall terminal in one round trip without
/// pulling an unbounded slice of a long transcript into memory.
const DEFAULT_SCROLLBACK_PAGE: usize = 200;

/// Failure detail returned when durable catch-up cannot be trusted. Kept
/// distinct from a legitimate empty page: an empty `Vec` from storage means
/// "no events in range," while this means "we don't know what's in range."
/// CR-05: silently flattening a storage/decode fault to an empty response
/// let a client resume live streaming while missing durable events with no
/// signal at all — that is the exact failure mode this type exists to
/// prevent.
fn history_catch_up_error(
    session_id: &str,
    detail: String,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({
            "error": "history_catch_up_failed",
            "sessionId": session_id,
            "detail": detail,
        })),
    )
}

/// EVT-004: does this session have a durable row or retained events?
///
/// Distinguishes "paged past the beginning of a real session's history" from
/// "this session never existed", which `events_before` alone cannot do - it
/// returns zero rows for both.
async fn session_has_durable_history(state: &DaemonState, id: &str) -> Result<bool, String> {
    let Some(storage) = state.storage.clone() else {
        return Ok(false);
    };
    let id = id.to_string();
    tokio::task::spawn_blocking(move || {
        let store = storage.blocking_lock();
        let exists = store
            .get_session(&id)
            .map_err(|error| error.to_string())?
            .is_some();
        let has_events = store.latest_seq(&id).map_err(|error| error.to_string())? > 0;
        Ok(exists || has_events)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Hard ceiling for one durable replay page.
const MAX_REPLAY_PAGE: usize = 1000;

/// Clamp a requested replay page size: unset or zero takes the default,
/// anything above the ceiling is capped.
fn clamp_replay_limit(limit: Option<usize>) -> usize {
    match limit {
        None | Some(0) => DEFAULT_SCROLLBACK_PAGE,
        Some(n) => n.min(MAX_REPLAY_PAGE),
    }
}

/// The client may stop paging from storage and attach live once the ring
/// replays contiguously from the page cursor; until then storage must keep
/// supplying the gap. Storage exhaustion also ends paging.
fn replay_page_complete(storage_complete: bool, ring_contiguous: bool) -> bool {
    storage_complete || ring_contiguous
}

/// `GET /sessions/{id}/events/replay?after=N&limit=M`: durable paged replay
/// for a client whose cursor fell off the conduit ring (the
/// `streamResyncRequired` path). Returns `{events, next, complete, ...}`;
/// the client repeats with `after=next` until `complete`, then reconnects to
/// `/events?after=next` and continues live. Additive: `/events` and
/// `/events/history` are unchanged.
pub(crate) async fn get_events_replay_page(
    State(state): State<DaemonState>,
    Path(id): Path<String>,
    Query(q): Query<AfterQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let limit = clamp_replay_limit(q.limit);
    let after = q.after.max(0);
    let Some(storage) = state.storage.clone() else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "session_not_found", "sessionId": id })),
        ));
    };
    let id2 = id.clone();
    let page = tokio::task::spawn_blocking(move || {
        let store = storage.blocking_lock();
        let page = store
            .events_page_after(&id2, after, limit)
            .map_err(|error| error.to_string())?;
        let latest = store.latest_seq(&id2).map_err(|error| error.to_string())?;
        Ok::<_, String>((page, latest))
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|inner| inner)
    .map_err(|detail| history_catch_up_error(&id, detail))?;
    let (page, durable_latest) = page;

    if page.rows.is_empty()
        && durable_latest == 0
        && !session_has_durable_history(&state, &id)
            .await
            .map_err(|detail| history_catch_up_error(&id, detail))?
    {
        return Err((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "session_not_found", "sessionId": id })),
        ));
    }

    let (events, skipped_seqs) = decode_page_rows(&id, &page.rows);

    let (ring_contiguous, high_water) = match state.get_session(&id) {
        Some(live) => (
            matches!(
                live.conduit.replay_after(page.next),
                ConduitReplay::Events(_)
            ),
            live.conduit.current_high_water().max(durable_latest),
        ),
        None => (false, durable_latest),
    };
    let complete = replay_page_complete(page.complete, ring_contiguous);
    Ok(Json(serde_json::json!({
        "sessionId": id,
        "after": after,
        "events": events,
        "next": page.next,
        "complete": complete,
        "highWaterMark": high_water,
        "skippedSeqs": skipped_seqs,
    })))
}

/// Decode a page of stored rows, skipping (and reporting) any row this build
/// cannot decode: a newer build's event kind, or the `quarantinedPayload`
/// marker that replaces a torn row (its bytes are in `events_quarantine`).
/// Such rows stay in the log on purpose, so failing the page would fail every
/// page that covers them for good; the resume fold skips the same rows.
fn decode_page_rows(
    session_id: &str,
    rows: &[rightkit_agent_engine_storage::EventRow],
) -> (Vec<ProtocolEvent>, Vec<i64>) {
    let mut events = Vec::with_capacity(rows.len());
    let mut skipped = Vec::new();
    for row in rows {
        match serde_json::from_str::<ProtocolEvent>(&row.payload_json) {
            Ok(event) => events.push(event),
            Err(error) => {
                tracing::warn!(session_id, seq = row.seq, %error,
                    "skipping undecodable durable event in an events page");
                skipped.push(row.seq);
            }
        }
    }
    (events, skipped)
}

/// Events one forward `/events/history` answer carries when the caller names no `limit` (API-11).
/// A longer tail is reached by repeating the request with `after=` the `x-next-after` response
/// header, while `x-has-more` says `true`.
const DEFAULT_HISTORY_PAGE: usize = 1000;
/// The most a caller can ask for in one `/events/history` answer. A caller that names a `limit`
/// above the default (the journeys use 2000) still gets it, up to this ceiling.
const MAX_HISTORY_PAGE: usize = 5000;

/// The route: forward reads (no `before`) are bounded by `limit` (default [`DEFAULT_HISTORY_PAGE`],
/// ceiling [`MAX_REPLAY_PAGE`]). The body stays the bare array old callers decode; the cursor is in
/// the headers `x-next-after` (the last returned seq, to pass as `after`) and `x-has-more`.
pub(crate) async fn get_events_history(
    State(state): State<DaemonState>,
    Path(id): Path<String>,
    Query(q): Query<AfterQuery>,
) -> Result<(axum::http::HeaderMap, Json<Vec<ProtocolEvent>>), (StatusCode, Json<serde_json::Value>)>
{
    let backward = q.before.is_some();
    let limit = match q.limit {
        None | Some(0) => DEFAULT_HISTORY_PAGE,
        Some(n) => n.min(MAX_HISTORY_PAGE),
    };
    let after = q.after;
    let query = AfterQuery {
        after: q.after,
        kind: q.kind.clone(),
        before: q.before,
        // One row past the page tells whether a tail remains. A kind filter runs after the read,
        // so it reads everything and the page is cut after filtering.
        limit: if backward {
            q.limit
        } else if q.kind.is_some() {
            None
        } else {
            Some(limit + 1)
        },
    };
    let Json(mut events) = get_events_history_all(State(state), Path(id), Query(query)).await?;
    let mut headers = axum::http::HeaderMap::new();
    if !backward {
        let has_more = events.len() > limit;
        events.truncate(limit);
        let next = events.last().map(seq_of).unwrap_or(after);
        if let Ok(value) = axum::http::HeaderValue::from_str(&next.to_string()) {
            headers.insert("x-next-after", value);
        }
        headers.insert(
            "x-has-more",
            axum::http::HeaderValue::from_static(if has_more { "true" } else { "false" }),
        );
    }
    Ok((headers, Json(events)))
}

/// The same read without the default bound: the in-process callers that must see the whole tail
/// (`main_runtime_session_host`) use it. An explicit `limit` still applies.
pub(crate) async fn get_events_history_all(
    State(state): State<DaemonState>,
    Path(id): Path<String>,
    Query(q): Query<AfterQuery>,
) -> Result<Json<Vec<ProtocolEvent>>, (StatusCode, Json<serde_json::Value>)> {
    // Durable ledger is canonical across daemon restart. A rehydrated live
    // session may exist with an empty conduit, so preferring it here loses
    // history precisely when clients reconnect after a restart.
    let mut stored_rows = false;
    let stored = if let Some(storage) = state.storage.clone() {
        let id2 = id.clone();
        let before = q.before;
        let limit = q.limit;
        let after = q.after;
        let query: Result<Vec<_>, String> = tokio::task::spawn_blocking(move || {
            let store = storage.blocking_lock();
            match (before, limit) {
                // Scrollback: a bounded page of the events immediately before
                // the client's lowest retained seq. This is what lets a TUI
                // hold a small window in memory and page backwards on demand
                // instead of keeping an entire transcript resident.
                (Some(before_seq), limit) => store
                    .events_before(&id2, before_seq, limit.unwrap_or(DEFAULT_SCROLLBACK_PAGE))
                    .map_err(|error| error.to_string()),
                // Forward paging with an explicit bound.
                (None, Some(limit)) => store
                    .events_after(&id2, after)
                    .map(|mut rows| {
                        rows.truncate(limit);
                        rows
                    })
                    .map_err(|error| error.to_string()),
                // Unbounded, as before. Kept so existing cursor-only clients
                // are unaffected by the addition of paging.
                (None, None) => store
                    .events_after(&id2, after)
                    .map_err(|error| error.to_string()),
            }
        })
        .await
        // A panicked/cancelled blocking task is exactly the same kind of
        // "we don't know what's in range" failure as a storage error below.
        .map_err(|join_error| join_error.to_string())
        .and_then(|inner| inner);

        let rows = query.map_err(|detail| history_catch_up_error(&id, detail))?;
        // The bare-array response has no room for `skippedSeqs`; skipped rows
        // are logged. A page of only skipped rows still answers from storage,
        // never from the live conduit.
        stored_rows = !rows.is_empty();
        decode_page_rows(&id, &rows).0
    } else {
        Vec::new()
    };
    let durable_exists = if !stored_rows {
        session_has_durable_history(&state, &id)
            .await
            .map_err(|detail| history_catch_up_error(&id, detail))?
    } else {
        true
    };
    let events = if stored_rows {
        stored
    } else if q.before.is_some() && durable_exists {
        // EVT-004: a backward page that came back empty means the client has
        // paged to the beginning of durable history. That is the normal
        // termination condition for scrollback, NOT a missing session —
        // returning 404 made "no more history" indistinguishable from "no
        // such session", so a reconnecting client could not terminate
        // backward paging cleanly.
        //
        // The durable-history check is required: `events_before` runs an
        // unconditional `WHERE session_id = ?` with no existence check, so an
        // unknown session also yields zero rows. Without it, paging an id
        // that never existed would answer `200 []` instead of 404.
        Vec::new()
    } else if let Some(live) = state.get_session(&id) {
        if let Some(before) = q.before {
            // A live-only session still obeys the backwards cursor & page bound.
            // The conduit is bounded; retain the newest qualifying rows in order.
            let mut page: Vec<_> = live
                .conduit
                .events_after(0)
                .into_iter()
                .filter(|event| seq_of(event) < before)
                .collect();
            let limit = q.limit.unwrap_or(DEFAULT_SCROLLBACK_PAGE);
            let discard = page.len().saturating_sub(limit);
            page.drain(..discard);
            page
        } else {
            live.conduit.events_after(q.after)
        }
    } else if durable_exists {
        Vec::new()
    } else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "session_not_found", "sessionId": id })),
        ));
    };

    let filtered = events
        .into_iter()
        .filter(|event| {
            serde_json::to_string(event)
                .ok()
                .map(|data| kind_matches(&data, &q.kind))
                .unwrap_or(false)
        })
        .collect();
    Ok(Json(filtered))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resync_event_serializes_as_terminal_stream_resync_kind() {
        let event = resync_event("s1", 3, 8, 12);
        let data = serde_json::to_value(&event).unwrap();
        // `$kind` is what client-side terminal detection reads; reusing the
        // existing kind keeps `streamResyncRequired` terminal unchanged.
        assert_eq!(data["$kind"], "streamResyncRequired");
        assert_eq!(data["afterSeq"], 3);
        assert_eq!(data["oldestAvailableSeq"], 8);
        assert_eq!(data["highWaterMark"], 12);
        // The cursor names a gap: seq sits one past anything observable.
        assert_eq!(data["seq"], 13);
        assert_eq!(data["sessionId"], "s1");
    }

    #[test]
    fn replay_resync_event_is_none_when_contiguous_replay_exists() {
        let replay = ConduitReplay::Events(Vec::new());
        assert!(replay_resync_event("s1", &replay).is_none());
    }

    #[test]
    fn replay_resync_event_carries_all_gap_fields() {
        let replay = ConduitReplay::ResyncRequired {
            after_seq: 1,
            oldest_available_seq: 3,
            high_water_mark: 5,
        };
        let event = replay_resync_event("s1", &replay).expect("resync signal owed");
        match event {
            ProtocolEvent::StreamResyncRequired {
                session_id,
                after_seq,
                oldest_available_seq,
                high_water_mark,
                ..
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(after_seq, 1);
                assert_eq!(oldest_available_seq, 3);
                assert_eq!(high_water_mark, 5);
            }
            _ => panic!("expected StreamResyncRequired"),
        }
    }

    // CR-06 / CR-02: reproduce the exact replay/live race the handler is
    // built to survive — subscribe, THEN publish, THEN replay — and prove
    // the `last_delivered_seq` dedup rule used in `get_events_sse`'s task
    // (seq <= last_delivered_seq on the live side is dropped) yields
    // exactly one delivery of the raced event instead of two. This drives
    // `rightkit_agent_engine_core::conduit::Conduit` directly rather than the full
    // axum handler, since the handler's dedup decision is a plain seq
    // comparison with no framework dependency.
    #[tokio::test]
    async fn replay_live_race_delivers_raced_event_exactly_once() {
        use rightkit_agent_engine_core::conduit::Conduit;

        fn ev(seq: i64) -> ProtocolEvent {
            ProtocolEvent::UserMessageSubmitted {
                session_id: "s1".into(),
                seq,
                created_at: "t".into(),
                text: format!("e{seq}"),
                nonce: None,
                trust: None,
                attachments: Vec::new(),
            }
        }

        let conduit = Conduit::new(16);
        conduit.publish(ev(1)); // durable seq 1, already acknowledged by client
        let after = 1_i64;

        // Mirrors `get_events_sse`: subscribe BEFORE running the replay
        // query, so a publish landing in the race window is never lost.
        let mut sub = conduit.subscribe();
        // Race window: a new event lands after subscribing but before the
        // replay query executes below.
        conduit.publish(ev(2));
        let replay = conduit.replay_after(after);

        let history = match replay {
            ConduitReplay::Events(events) => events,
            ConduitReplay::ResyncRequired { .. } => panic!("contiguous replay expected"),
        };
        let mut delivered = Vec::new();
        let mut last_delivered_seq = after;
        for event in &history {
            delivered.push(seq_of(event));
            last_delivered_seq = last_delivered_seq.max(seq_of(event));
        }
        assert_eq!(delivered, vec![2], "replay must recover the raced event");

        // The live subscriber, having been created before the publish,
        // also has event 2 queued. The dedup rule must drop it.
        match sub.recv().await {
            ConduitReceive::Event(event) => {
                let seq = seq_of(&event);
                if seq <= last_delivered_seq {
                    // Correctly dropped as a duplicate — do not deliver.
                } else {
                    delivered.push(seq);
                }
            }
            other => panic!("expected the raced live event, got {other:?}"),
        }

        assert_eq!(
            delivered,
            vec![2],
            "the raced event must be delivered exactly once, not once from replay and once live"
        );
    }

    // CR-03: a lag resync must be derived from the last seq actually
    // delivered to the subscriber, not from the stale original request
    // cursor — otherwise catch-up re-walks events the subscriber already
    // received live, compounding with CR-02's dedup in the wrong direction
    // (a resync naming an already-delivered seq is at least redundant, and
    // naming a seq indistinguishable from "never delivered" invites either
    // silent gaps or unnecessary re-delivery).
    #[test]
    fn lag_resync_uses_last_delivered_seq_not_original_request_cursor() {
        let original_after = 1_i64;
        // Client received live events up through seq 40 after the initial
        // request cursor of 1.
        let last_delivered_seq = 40_i64;
        let event = resync_event("s1", last_delivered_seq, 41, 40);
        match event {
            ProtocolEvent::StreamResyncRequired { after_seq, .. } => {
                assert_eq!(
                    after_seq, last_delivered_seq,
                    "resync must name the last-delivered cursor"
                );
                assert_ne!(
                    after_seq, original_after,
                    "resync must not regress to the stale original request cursor"
                );
            }
            _ => panic!("expected StreamResyncRequired"),
        }
    }

    // CR-05: a storage/decode failure during durable catch-up must surface
    // as a structured non-success error, not an empty `Vec` indistinguishable
    // from "no events in range".
    #[test]
    fn replay_limit_clamps_default_and_ceiling() {
        assert_eq!(clamp_replay_limit(None), DEFAULT_SCROLLBACK_PAGE);
        assert_eq!(clamp_replay_limit(Some(0)), DEFAULT_SCROLLBACK_PAGE);
        assert_eq!(clamp_replay_limit(Some(7)), 7);
        assert_eq!(clamp_replay_limit(Some(usize::MAX)), MAX_REPLAY_PAGE);
    }

    #[test]
    fn replay_page_completes_on_storage_exhaustion_or_ring_contiguity() {
        assert!(!replay_page_complete(false, false));
        assert!(replay_page_complete(true, false));
        assert!(replay_page_complete(false, true));
    }

    /// A cursor evicted from the ring resyncs; paging from storage to the
    /// ring's oldest seq then makes the ring contiguous so live can resume.
    #[test]
    fn evicted_cursor_becomes_ring_contiguous_after_paging_forward() {
        use rightkit_agent_engine_core::conduit::Conduit;
        let conduit = Conduit::new(16);
        for seq in 1..=3 {
            conduit.publish(ProtocolEvent::UserMessageSubmitted {
                session_id: "s1".into(),
                seq,
                created_at: "t".into(),
                text: format!("e{seq}"),
                nonce: None,
                trust: None,
                attachments: Vec::new(),
            });
        }
        // Simulate eviction of seq 1..=2 from a fresh ring holding only 3.
        let late = Conduit::new(16);
        late.publish(conduit.events_after(2).remove(0));
        assert!(matches!(
            late.replay_after(0),
            ConduitReplay::ResyncRequired { .. }
        ));
        assert!(matches!(late.replay_after(2), ConduitReplay::Events(_)));
    }

    #[test]
    fn history_catch_up_error_is_structured_and_non_success() {
        let (status, body) = history_catch_up_error("s1", "disk read failed".to_string());
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let value = body.0;
        assert_eq!(value["error"], "history_catch_up_failed");
        assert_eq!(value["sessionId"], "s1");
        assert_eq!(value["detail"], "disk read failed");
    }

    #[test]
    fn a_frame_that_cannot_serialize_is_none_not_an_empty_string() {
        struct Unserializable;
        impl serde::Serialize for Unserializable {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("refused"))
            }
        }
        assert_eq!(frame_data(&Unserializable), None);
        assert_eq!(
            frame_data(&serde_json::json!({"seq": 1})).as_deref(),
            Some("{\"seq\":1}")
        );
    }

    #[test]
    fn a_negative_cursor_reads_as_zero_and_a_real_one_is_kept() {
        assert_eq!(clamp_cursor(-7), 0);
        assert_eq!(clamp_cursor(0), 0);
        assert_eq!(clamp_cursor(41), 41);
    }
}

#[cfg(test)]
mod history_resync_tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use rightkit_agent_engine_protocol::ProtocolEvent;
    use tower::ServiceExt;

    use crate::api::{build_router, DaemonState};

    /// A daemon that came back on a database holding `count` events of a session
    /// no live session has been rebuilt for.
    fn state_with_history(count: i64) -> DaemonState {
        crate::scratch_state::use_scratch_state();
        let mut store =
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage");
        store
            .create_session(&rightkit_agent_engine_storage::SessionRow {
                id: "s-history".into(),
                title: "History".into(),
                workspace_root: std::env::temp_dir().to_string_lossy().into_owned(),
                created_at: "t".into(),
                updated_at: "t".into(),
                parent_session_id: None,
                role: None,
                status: "dormant".into(),
                config_json: "{}".into(),
                tags: String::new(),
                recovery_marker: None,
            })
            .expect("session row");
        for seq in 1..=count {
            let event = ProtocolEvent::UserMessageSubmitted {
                session_id: "s-history".into(),
                seq,
                created_at: "t".into(),
                text: format!("message {seq}"),
                nonce: None,
                trust: None,
                attachments: Vec::new(),
            };
            store
                .append_event_at_seq(
                    "s-history",
                    seq,
                    "userMessageSubmitted",
                    &serde_json::to_string(&event).expect("payload"),
                )
                .expect("append");
        }
        DaemonState::new("").with_storage(std::sync::Arc::new(tokio::sync::Mutex::new(store)))
    }

    async fn history(app: &axum::Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    fn seqs(rows: &serde_json::Value) -> Vec<i64> {
        rows.as_array()
            .expect("events/history returns an array")
            .iter()
            .map(|row| {
                row["seq"]
                    .as_i64()
                    .expect("every durable event carries a seq")
            })
            .collect()
    }

    /// EVT-004 / OPS-005: a reconnecting client pages backwards from the tail to
    /// the beginning, or catches up from its last cursor, with no gap or overlap.
    #[tokio::test]
    async fn reconnecting_client_rebuilds_the_durable_order_by_paging_and_by_cursor() {
        let app = build_router(state_with_history(5));
        let mut cursor = 6_i64;
        let mut pages = Vec::new();
        loop {
            let (status, rows) = history(
                &app,
                &format!("/sessions/s-history/events/history?before={cursor}&limit=2"),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{rows}");
            let page = seqs(&rows);
            if page.is_empty() {
                break;
            }
            let lowest = *page.iter().min().unwrap();
            assert!(lowest < cursor, "a backward page must precede its cursor");
            cursor = lowest;
            pages.push(page);
        }
        let paged: Vec<i64> = pages.into_iter().rev().flatten().collect();
        assert_eq!(paged, vec![1, 2, 3, 4, 5]);

        let (status, rows) = history(&app, "/sessions/s-history/events/history?after=2").await;
        assert_eq!(status, StatusCode::OK, "{rows}");
        assert_eq!(seqs(&rows), vec![3, 4, 5]);
    }

    /// EVT-004 regression: ending backward paging with an empty page must not
    /// turn a session that never existed into a silent success.
    #[tokio::test]
    async fn unknown_session_still_404s_even_when_paging_backwards() {
        let app = build_router(state_with_history(1));
        for uri in [
            "/sessions/never-existed/events/history?before=100&limit=2",
            "/sessions/never-existed/events/history",
        ] {
            let (status, body) = history(&app, uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
        }
    }
}
