//! Engine-to-extension agent fill queue (P6.5): bridges `AgentEngine`'s `FillSink` (`vault.grant.fill`)
//! to the paired browser extension (`popup.agent_fill`) without ever exposing the secret back to the agent.
//!
//! Entries expire after 15 seconds, are capped at 4 pending fills, are single-use on take, and are wiped
//! immediately when the vault locks or drops.
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rightkit_vault_agent::{FillRequest, FillSink};
use zeroize::Zeroizing;

use crate::lock;

const MAX_PENDING_FILLS: usize = 4;
const FILL_TTL: Duration = Duration::from_secs(15);

struct PendingFill {
    host: String,
    target: String,
    item_id: String,
    secret: Zeroizing<String>,
    until: Instant,
}

#[derive(Default)]
pub struct BrowserFillQueue {
    entries: Mutex<Vec<PendingFill>>,
}

impl BrowserFillQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take the oldest unexpired fill matching `host` and `target` (single-use).
    pub fn take(&self, host: &str, target: &str) -> Option<(String, Zeroizing<String>)> {
        let now = Instant::now();
        let mut entries = lock(&self.entries);
        entries.retain(|e| e.until > now);
        let pos = entries
            .iter()
            .position(|e| e.host.eq_ignore_ascii_case(host) && e.target == target)?;
        let item = entries.remove(pos);
        Some((item.item_id, item.secret))
    }

    /// Drop every pending fill immediately (called when the vault locks).
    pub fn clear(&self) {
        lock(&self.entries).clear();
    }
}

impl FillSink for BrowserFillQueue {
    fn fill(&self, request: FillRequest<'_>) -> Result<(), &'static str> {
        let now = Instant::now();
        let mut entries = lock(&self.entries);
        entries.retain(|e| e.until > now);
        if entries.len() >= MAX_PENDING_FILLS {
            return Err("fill_queue_full");
        }
        entries.push(PendingFill {
            host: request.host.to_string(),
            target: request.target.to_string(),
            item_id: request.item_id.to_string(),
            secret: Zeroizing::new(request.secret.expose().to_string()),
            until: now + FILL_TTL,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::SecretString;

    #[test]
    fn fill_queue_is_single_use_and_cleared_on_lock() {
        let queue = BrowserFillQueue::new();
        let secret = SecretString::new("synthetic-fill-secret".into());
        assert!(queue
            .fill(FillRequest {
                host: "example.com",
                target: "password",
                item_id: "item-1",
                secret: &secret,
            })
            .is_ok());
        assert!(queue.take("other.com", "password").is_none());
        let taken = queue.take("example.com", "password");
        assert_eq!(
            taken.as_ref().map(|(id, v)| (id.as_str(), v.as_str())),
            Some(("item-1", "synthetic-fill-secret"))
        );
        assert!(queue.take("example.com", "password").is_none());

        assert!(queue
            .fill(FillRequest {
                host: "example.com",
                target: "password",
                item_id: "item-2",
                secret: &secret,
            })
            .is_ok());
        queue.clear();
        assert!(queue.take("example.com", "password").is_none());
    }
}
