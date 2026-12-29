//! What a resident host logs about its callers: a summary of connects and disconnects, and why a
//! peer was refused. The application supplies the sinks.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::peer_image::rejected_peer;
use crate::{PeerFailureKind, ServiceEvent};

/// Where a resident host's events go.
pub trait ResidentLog: Send + Sync {
    fn info(&self, event: &str, fields: Value);
    fn warn(&self, event: &str, fields: Value);
    fn error(&self, event: &str, fields: Value);
    /// The security log.
    fn security(&self, event: &str, fields: Value);
}

/// A caller-supplied string cut to what a log line may carry.
pub fn label(app: &str) -> String {
    app.chars().take(64).collect()
}

const CHURN_APPS: usize = 16;
const CHURN_WINDOW: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Agg {
    seen: HashSet<String>,
    attaches: u64,
    detaches: u64,
    per_app: BTreeMap<String, (u64, u64)>,
    since: Option<Instant>,
}

/// The attached connections by app name, and the churn summary.
#[derive(Default)]
pub struct ClientRoster {
    clients: Mutex<HashMap<u64, String>>,
    churn: Mutex<Agg>,
}

impl ClientRoster {
    /// Whether any connection is attached under `app`.
    pub fn attached(&self, app: &str) -> bool {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|known| known == app)
    }

    /// Forget a closed connection.
    pub fn closed(&self, conn: u64, log: &dyn ResidentLog) {
        let app = self
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&conn);
        if let Some(app) = app {
            self.note(false, &label(&app), log);
        }
    }

    /// Track and log one host event.
    pub fn observe(&self, event: &ServiceEvent, log: &dyn ResidentLog) {
        match event {
            ServiceEvent::ConnectionOpened { conn, app } => {
                self.clients
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(*conn, app.clone());
                self.note(true, &label(app), log);
            }
            ServiceEvent::ConnectionRejected { app, reason } => log.warn(
                "resident.client.rejected",
                json!({ "app": label(app), "reason": label(reason) }),
            ),
            ServiceEvent::PeerRejected { reason } => {
                let (pid, image) = rejected_peer(reason);
                log.warn(
                    "resident.peer_rejected",
                    json!({
                        "reason": label(reason),
                        "pid": pid,
                        "image": image,
                    }),
                );
                let lower = reason.to_ascii_lowercase();
                let class = if lower.contains("access is denied") || lower.contains("os error 5") {
                    "access_denied"
                } else if lower.contains("pid") {
                    "verify_failed"
                } else {
                    "other"
                };
                log.security(
                    "resident.peer_rejected",
                    json!({ "reason": class, "pid": pid, "image": image }),
                );
            }
            ServiceEvent::PeerUnidentified {
                pid,
                image,
                kind,
                reason,
            } => {
                let image = image
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned());
                log.warn(
                    "resident.peer_rejected",
                    json!({ "reason": label(reason), "pid": pid, "image": image }),
                );
                let class = if matches!(kind, PeerFailureKind::Elevated) {
                    "access_denied"
                } else {
                    "other"
                };
                log.security(
                    "resident.peer_rejected",
                    json!({ "reason": class, "pid": pid, "image": image }),
                );
            }
            ServiceEvent::TableFull {
                limit,
                reserved,
                pre_handshake,
                attached,
                peer_pid,
            } => log.warn(
                "resident.table_full",
                json!({ "limit": limit, "reserved": reserved, "pre_handshake": pre_handshake,
                    "attached": attached, "peer_pid": peer_pid }),
            ),
            ServiceEvent::Denied { conn, app, method } => log.warn(
                "resident.client.denied",
                json!({ "conn": conn, "app": label(app), "method": label(method) }),
            ),
            ServiceEvent::HandoffRequested { by_role, by_rank } => log.info(
                "resident.handoff",
                json!({ "by_role": label(by_role), "by_rank": by_rank }),
            ),
            ServiceEvent::FrameTooLarge {
                conn,
                method,
                kind,
                limit,
            } => log.warn(
                "resident.frame_too_large",
                json!({ "conn": conn, "method": label(method), "kind": kind, "limit": limit }),
            ),
            ServiceEvent::Started { .. } | ServiceEvent::Released => {}
        }
    }

    fn note(&self, attach: bool, app: &str, log: &dyn ResidentLog) {
        let mut agg = self.churn.lock().unwrap_or_else(|e| e.into_inner());
        {
            let key = if agg.per_app.len() < CHURN_APPS || agg.per_app.contains_key(app) {
                app
            } else {
                "other"
            };
            let entry = agg.per_app.entry(key.to_string()).or_default();
            if attach {
                entry.0 += 1;
            } else {
                entry.1 += 1;
            }
        }
        if attach {
            if agg.seen.len() < 64 && agg.seen.insert(app.to_string()) {
                log.info(
                    "resident.client.attach",
                    json!({ "app": app, "first": true }),
                );
            } else {
                agg.attaches += 1;
            }
        } else {
            agg.detaches += 1;
        }
        let since = *agg.since.get_or_insert_with(Instant::now);
        if since.elapsed() >= CHURN_WINDOW {
            if agg.attaches > 0 || agg.detaches > 0 {
                log.info(
                    "resident.client.churn",
                    json!({
                        "attaches": agg.attaches,
                        "detaches": agg.detaches,
                        "window_s": CHURN_WINDOW.as_secs(),
                        "per_app": agg
                            .per_app
                            .iter()
                            .map(|(app, (a, d))| (app.clone(), json!({ "attaches": a, "detaches": d })))
                            .collect::<serde_json::Map<String, Value>>(),
                    }),
                );
            }
            agg.attaches = 0;
            agg.detaches = 0;
            agg.per_app.clear();
            agg.since = Some(Instant::now());
        }
    }
}
