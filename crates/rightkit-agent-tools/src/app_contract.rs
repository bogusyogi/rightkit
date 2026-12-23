//! Typed declaration of an app CLI contract. This validates declarations, not runtime behavior.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub const APP_CONTRACT_SCHEMA_ID: &str = "rightkit-agent-tools/app-contract/1";
pub const APP_CONTRACT_VERSION: u32 = 2;
pub const APP_CONTRACT_MAX_BYTES: usize = 1024 * 1024;
/// Structural schema only. Qualification must also use [`AppContract::parse`] for cross-field,
/// exposure and duplicate-member checks; neither validates the implementation behind a contract.
pub const APP_CONTRACT_SCHEMA: &str = include_str!("app-contract.schema.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppContract {
    pub contract: String,
    pub contract_version: u32,
    pub schema: String,
    pub app: String,
    pub app_version: String,
    pub bundle_id: String,
    pub platforms: Vec<String>,
    pub exit_codes: Value,
    pub conventions: Value,
    pub tools: Vec<AppTool>,
    /// The seven obligations an Orthic app meets to be part of Prana (R11 A20; RightKit
    /// `docs/NATIVE-APP-CONTRACT.md` section 1). Absent on a contract written before them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obligations: Option<AppObligations>,
}

/// What an app promises Prana. Lines 1 to 3 make a sense, 4 and 5 a hand; 6 and 7 bind both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppObligations {
    /// 1. One event per thing that happens, with a stable key.
    pub emits_events: bool,
    /// Events can be replayed from a durable cursor after a gap; without it Prana reads the app's
    /// state back instead of assuming it missed nothing (section 2, rule 9).
    #[serde(default)]
    pub replays_events: bool,
    /// 2. Origin on everything handed over: Adrian, a system of record, an agent or a third party.
    pub states_origin: bool,
    /// 3. The raw record stays reachable by reference on the user's machine.
    pub keeps_raw_record: bool,
    /// 4. Work only as a delegation with a scoped result, each act under the effect key given.
    pub accepts_delegation: bool,
    /// 5. Answers "did this happen, and what is the state now?".
    pub answers_read_back: bool,
    /// 6. Purges by source id and confirms.
    pub honours_forget: bool,
    /// 7. Holds no secret and no authority of its own for Prana.
    pub holds_no_secret: bool,
}

/// What an app's obligations make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppRole {
    /// Lines 1 to 3, 6 and 7.
    Sense,
    /// A sense that also meets 4 and 5.
    Hand,
    /// Neither: Prana treats it as not part of the loop.
    Outside,
}

impl AppObligations {
    pub fn role(&self) -> AppRole {
        let binding = self.honours_forget && self.holds_no_secret;
        let sense = self.emits_events && self.states_origin && self.keeps_raw_record && binding;
        if sense && self.accepts_delegation && self.answers_read_back {
            AppRole::Hand
        } else if sense {
            AppRole::Sense
        } else {
            AppRole::Outside
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppTool {
    pub name: String,
    pub summary: String,
    pub input_schema: Value,
    pub output_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events_schema: Option<Value>,
    pub effect: AppEffect,
    pub approval: AppApproval,
    pub availability: AppAvailability,
    pub licence: String,
    pub long_running: bool,
    pub idempotent: bool,
    /// Capability fields (R11 A20, `docs/NATIVE-APP-CONTRACT.md` section 2), each absent on a
    /// contract written before them. The scopes a call must hold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_scopes: Vec<String>,
    /// Whether a running call can be cancelled (requested, stopped before any effect, or too late).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancellable: Option<bool>,
    /// How an effect is settled: by the app's receipt, by a read-back, or not at all (a read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<AppVerification>,
    /// The schema revision a call names; an app refuses a revision it does not support by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_revision: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppVerification {
    None,
    Receipt,
    ReadBack,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppEffect {
    Read,
    Write,
    External,
    Spend,
    Destroy,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppApproval {
    None,
    Yes,
    InApp,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppAvailability {
    Engine,
    Host,
    Approval,
}

/// What a call does, which settles its effect, its approval, its availability and whether a repeat is the same
/// call.
#[derive(Debug, Clone, Copy)]
pub enum ToolUse {
    /// Reads and needs no approval; a repeat is the same call.
    Read,
    /// Shuts access: a write that needs no approval, and a repeat is the same call.
    Lock,
    /// Makes something new each time: a read that needs no approval.
    Generate,
    /// Uses a stored secret, so the owner approves each use in the app.
    Secret(AppEffect),
}

impl AppTool {
    /// A free, short tool with no scopes and no capability fields, its policy fields derived from `usage`.
    /// A tool that differs sets the field on the result.
    pub fn for_use(
        name: &str,
        summary: &str,
        input_schema: Value,
        output_schema: Value,
        usage: ToolUse,
    ) -> Self {
        let (effect, approval, idempotent) = match usage {
            ToolUse::Read => (AppEffect::Read, AppApproval::None, true),
            ToolUse::Lock => (AppEffect::Write, AppApproval::None, true),
            ToolUse::Generate => (AppEffect::Read, AppApproval::None, false),
            ToolUse::Secret(effect) => (effect, AppApproval::InApp, false),
        };
        Self {
            name: name.to_string(),
            summary: summary.to_string(),
            input_schema,
            output_schema,
            events_schema: None,
            effect,
            availability: if approval == AppApproval::InApp {
                AppAvailability::Approval
            } else {
                AppAvailability::Engine
            },
            approval,
            licence: "free".to_string(),
            long_running: false,
            idempotent,
            required_scopes: Vec::new(),
            cancellable: None,
            verification: None,
            schema_revision: None,
        }
    }
}

#[cfg(test)]
mod for_use_tests {
    use super::*;

    #[test]
    fn each_use_settles_approval_availability_and_repeats() {
        for (usage, effect, approval, availability, idempotent) in [
            (ToolUse::Read, "read", "none", "engine", true),
            (ToolUse::Lock, "write", "none", "engine", true),
            (ToolUse::Generate, "read", "none", "engine", false),
            (
                ToolUse::Secret(AppEffect::Read),
                "read",
                "in_app",
                "approval",
                false,
            ),
            (
                ToolUse::Secret(AppEffect::Write),
                "write",
                "in_app",
                "approval",
                false,
            ),
        ] {
            let tool = AppTool::for_use("a", "b", Value::Null, Value::Null, usage);
            let wire = serde_json::to_value(&tool).unwrap_or_default();
            assert_eq!(wire["effect"], effect);
            assert_eq!(wire["approval"], approval);
            assert_eq!(wire["availability"], availability);
            assert_eq!(wire["idempotent"], idempotent);
        }
    }
}

impl AppContract {
    /// Parse a size-bounded declaration and enforce its structural and policy rules.
    pub fn parse(json: &str) -> Result<Self, String> {
        if json.len() > APP_CONTRACT_MAX_BYTES {
            return Err("contract exceeds size limit".into());
        }
        let _: CheckedValue =
            serde_json::from_str(json).map_err(|_| "invalid contract JSON".to_string())?;
        let contract: Self =
            serde_json::from_str(json).map_err(|_| "invalid contract JSON".to_string())?;
        contract.validate()?;
        Ok(contract)
    }

    /// Validate a declaration; does not certify its schemas or the implementation behind it.
    pub fn validate(&self) -> Result<(), String> {
        if self.contract_version != APP_CONTRACT_VERSION || self.schema != APP_CONTRACT_SCHEMA_ID {
            return Err("unsupported contract version or schema".into());
        }
        if [
            self.app.as_str(),
            self.app_version.as_str(),
            self.bundle_id.as_str(),
        ]
        .iter()
        .any(|s| s.trim().is_empty())
            || self.contract != format!("{}-cli", self.app)
            || self.platforms.is_empty()
            || self.platforms.iter().any(|s| s.trim().is_empty())
            || !self.exit_codes.is_object()
            || !self.conventions.is_object()
        {
            return Err("invalid contract metadata".into());
        }
        let profile = crate::AppProfile::for_app(&self.app.to_ascii_lowercase());
        let mut names = HashSet::new();
        for tool in &self.tools {
            if tool.name.trim().is_empty()
                || tool.summary.trim().is_empty()
                || tool.licence.trim().is_empty()
                || !tool.input_schema.is_object()
                || !tool.output_schema.is_object()
                || tool.events_schema.as_ref().is_some_and(|s| !s.is_object())
                || !names.insert(&tool.name)
                || profile.command_forbidden(&tool.name)
                || (profile.sensitive
                    && tool
                        .name
                        .split(|c: char| !c.is_ascii_alphanumeric())
                        .any(|part| {
                            crate::exposure::GENERIC_READ_METHODS
                                .iter()
                                .any(|m| part.eq_ignore_ascii_case(m))
                        }))
            {
                return Err("invalid or forbidden tool declaration".into());
            }
            let allowed = match tool.effect {
                AppEffect::Read | AppEffect::Write => true,
                AppEffect::External | AppEffect::Destroy => tool.approval != AppApproval::None,
                AppEffect::Spend => tool.approval == AppApproval::InApp,
            };
            if !allowed {
                return Err("approval below effect floor".into());
            }
        }
        Ok(())
    }

    /// Serialize a valid declaration for the host or release checker.
    pub fn export(&self) -> Result<String, String> {
        self.validate()?;
        let json = serde_json::to_string(self).map_err(|_| "cannot encode contract".to_string())?;
        if json.len() > APP_CONTRACT_MAX_BYTES {
            return Err("contract exceeds size limit".into());
        }
        Ok(json)
    }
}

// Decode every object through this visitor before interpreting the typed contract, so duplicate
// members cannot be hidden in a nested schema or in metadata.
struct CheckedValue;
impl<'de> Deserialize<'de> for CheckedValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, SeqAccess, Visitor};
        struct CheckedVisitor;
        impl<'de> Visitor<'de> for CheckedVisitor {
            type Value = CheckedValue;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON without duplicate object members")
            }
            fn visit_bool<E: Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CheckedValue)
            }
            fn visit_i64<E: Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CheckedValue)
            }
            fn visit_u64<E: Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CheckedValue)
            }
            fn visit_f64<E: Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CheckedValue)
            }
            fn visit_str<E: Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(CheckedValue)
            }
            fn visit_string<E: Error>(self, _: String) -> Result<Self::Value, E> {
                Ok(CheckedValue)
            }
            fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
                Ok(CheckedValue)
            }
            fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
                Ok(CheckedValue)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<CheckedValue>()?.is_some() {}
                Ok(CheckedValue)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut names = HashSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !names.insert(key) {
                        return Err(A::Error::custom("duplicate object member"));
                    }
                    map.next_value::<CheckedValue>()?;
                }
                Ok(CheckedValue)
            }
        }
        deserializer.deserialize_any(CheckedVisitor)
    }
}
