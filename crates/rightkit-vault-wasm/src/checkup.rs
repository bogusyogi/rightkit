//! Check-up: which items need attention, and why. The rules are `rightkit-vault-health`'s; no password leaves.
#![deny(unsafe_code)]

use rightkit_password_vault::revealable::has_totp_seed;
use rightkit_password_vault::AGENT_COLLECTION;
use rightkit_vault_health::{analyze, HealthInput};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::error::{from_vault, Result};
use crate::session::{seconds, to_json, Core};

const PASSWORD_FIELD: &str = "password";

#[derive(Serialize)]
struct Finding {
    id: String,
    /// Of `weak`, `reused` and `old`.
    issues: Vec<&'static str>,
}

impl Core {
    /// `[{id, issues}]` as JSON, for the items with a password that have an issue.
    pub fn check_up(&self, now_seconds: f64) -> Result<String> {
        self.check_open()?;
        let now = seconds(now_seconds)?;
        let reserved: Vec<String> = self
            .folder_names()?
            .into_iter()
            .filter(|(_, name)| name == AGENT_COLLECTION)
            .map(|(id, _)| id)
            .collect();
        let mut inputs = Vec::new();
        for item in self.summaries()? {
            if reserved.contains(&item.collection)
                || !item.secret_fields.iter().any(|f| f == PASSWORD_FIELD)
            {
                continue;
            }
            let secret = self
                .vault()
                .reveal(&item.id, PASSWORD_FIELD)
                .map_err(from_vault)?;
            inputs.push(HealthInput {
                password: Zeroizing::new(secret.expose().to_string()),
                age_secs: (item.updated_at > 0).then(|| now.saturating_sub(item.updated_at)),
                has_totp: has_totp_seed(&item.secret_fields),
                item_id: item.id,
                origins: item.origins,
                username: item.username,
            });
        }
        let found: Vec<Finding> = analyze(&inputs)
            .items
            .into_iter()
            .filter_map(|health| {
                let issues: Vec<&'static str> = [
                    (health.weak, "weak"),
                    (health.reused_group.is_some(), "reused"),
                    (health.old, "old"),
                ]
                .into_iter()
                .filter_map(|(holds, name)| holds.then_some(name))
                .collect();
                (!issues.is_empty()).then_some(Finding {
                    id: health.item_id,
                    issues,
                })
            })
            .collect();
        to_json(&found)
    }
}
