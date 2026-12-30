//! Per-site rules: the owner's off switch, the opt-in for localhost and private-network origins, and the versioned table
//! of related origins with a strict parser. The shipped table is empty on purpose.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::frames::{host_of, propose_origin};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteRules {
    pub disabled: Vec<String>,
    pub opt_ins: Vec<String>,
}

pub const MAX_SITE_RULE_ENTRIES: usize = 1000;

/// ".box" is also a public gTLD, so a public ".box" host needs an opt-in too: the safe error.
const PRIVATE_SUFFIXES: [&str; 9] = [
    ".local",
    ".localdomain",
    ".lan",
    ".home.arpa",
    ".internal",
    ".intranet",
    ".corp",
    ".home",
    ".box",
];

pub fn host_class(host: &str) -> &'static str {
    let lower = host.to_lowercase();
    let name = lower.strip_suffix('.').unwrap_or(&lower);
    if name == "localhost" || name.ends_with(".localhost") {
        "localhost"
    } else if !name.contains('.') || PRIVATE_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        "private"
    } else {
        "public"
    }
}

pub fn site_verdict(rules: &SiteRules, url: &str) -> Result<(), &'static str> {
    let origin = propose_origin(url).map_err(|_| "bad_origin")?;
    let host = host_of(&origin);
    if rules.disabled.contains(&host) {
        return Err("site_off");
    }
    let class = host_class(&host);
    if class == "public" || rules.opt_ins.contains(&origin) {
        return Ok(());
    }
    Err(if class == "localhost" {
        "localhost_not_opted_in"
    } else {
        "private_not_opted_in"
    })
}

fn host_name(name: &str) -> bool {
    name.split('.').all(|label| {
        let b = label.as_bytes();
        let edge = |c: Option<&u8>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        (1..=63).contains(&b.len())
            && edge(b.first())
            && edge(b.last())
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
    })
}

/// Switches a host off, compared exactly. Idempotent.
pub fn disable_site(rules: &SiteRules, host: &str) -> Result<SiteRules, &'static str> {
    let name = host.trim().to_lowercase();
    if name.len() > 253 || !host_name(&name) {
        return Err("bad_host");
    }
    let mut out = rules.clone();
    if !out.disabled.contains(&name) {
        if out.disabled.len() >= MAX_SITE_RULE_ENTRIES {
            return Err("limit");
        }
        out.disabled.push(name);
    }
    Ok(out)
}

pub fn enable_site(rules: &SiteRules, host: &str) -> SiteRules {
    let name = host.trim().to_lowercase();
    let mut out = rules.clone();
    out.disabled.retain(|e| *e != name);
    out
}

pub fn opt_in_origin(rules: &SiteRules, url: &str) -> Result<SiteRules, &'static str> {
    let origin = propose_origin(url).map_err(|_| "bad_origin")?;
    if host_class(&host_of(&origin)) == "public" {
        return Err("public_host");
    }
    let mut out = rules.clone();
    if !out.opt_ins.contains(&origin) {
        if out.opt_ins.len() >= MAX_SITE_RULE_ENTRIES {
            return Err("limit");
        }
        out.opt_ins.push(origin);
    }
    Ok(out)
}

pub fn withdraw_opt_in(rules: &SiteRules, origin: &str) -> SiteRules {
    let mut out = rules.clone();
    out.opt_ins.retain(|e| e != origin);
    out
}

pub const RELATED_TABLE_VERSION: i64 = 1;
pub const MAX_RELATED_TABLE_BYTES: usize = 65_536;
const MAX_GROUPS: usize = 500;
const MAX_GROUP_ORIGINS: usize = 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelatedGroup {
    pub id: String,
    pub origins: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelatedTable {
    pub version: i64,
    pub groups: Vec<RelatedGroup>,
}

fn exact_keys(value: &Value, keys: [&str; 2]) -> bool {
    value
        .as_object()
        .is_some_and(|r| r.len() == 2 && keys.iter().all(|k| r.contains_key(*k)))
}

fn group_id(id: &str) -> bool {
    let b = id.as_bytes();
    (1..=64).contains(&b.len())
        && b.first() != Some(&b'-')
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Strict: bounded size, exact keys, the one version, canonical https origins of public hosts, none twice. Any failure
/// refuses the whole table.
pub fn parse_related_table(text: &str) -> Result<RelatedTable, &'static str> {
    if text.len() > MAX_RELATED_TABLE_BYTES {
        return Err("too_large");
    }
    let top: Value = serde_json::from_str(text).map_err(|_| "malformed")?;
    if !exact_keys(&top, ["groups", "version"]) {
        return Err("malformed");
    }
    if top["version"].as_f64() != Some(RELATED_TABLE_VERSION as f64) {
        return Err("unsupported_version");
    }
    let raw = top["groups"]
        .as_array()
        .filter(|g| g.len() <= MAX_GROUPS)
        .ok_or("malformed")?;
    let mut groups = Vec::new();
    let mut ids = HashSet::new();
    let mut seen = HashSet::new();
    for item in raw {
        if !exact_keys(item, ["id", "origins"]) {
            return Err("malformed");
        }
        let id = item["id"]
            .as_str()
            .filter(|id| group_id(id) && ids.insert(id.to_string()))
            .ok_or("bad_group_id")?;
        let list = item["origins"]
            .as_array()
            .filter(|o| !o.is_empty() && o.len() <= MAX_GROUP_ORIGINS)
            .ok_or("bad_group")?;
        let mut origins = Vec::new();
        for candidate in list {
            let candidate = candidate.as_str().ok_or("bad_origin")?;
            if propose_origin(candidate).as_deref() != Ok(candidate) {
                return Err("bad_origin");
            }
            if host_class(&host_of(candidate)) != "public" {
                return Err("non_public_origin");
            }
            if !seen.insert(candidate.to_string()) {
                return Err("ambiguous_origin");
            }
            origins.push(candidate.to_string());
        }
        groups.push(RelatedGroup {
            id: id.into(),
            origins,
        });
    }
    Ok(RelatedTable {
        version: RELATED_TABLE_VERSION,
        groups,
    })
}

pub fn parsed_table_json(text: &str) -> Value {
    match parse_related_table(text) {
        Ok(table) => json!({ "ok": true, "table": table }),
        Err(reason) => json!({ "ok": false, "reason": reason }),
    }
}

pub fn related_origins(table: &RelatedTable, origin: &str) -> Vec<String> {
    if propose_origin(origin).as_deref() != Ok(origin) {
        return Vec::new();
    }
    table
        .groups
        .iter()
        .find(|g| g.origins.iter().any(|o| o == origin))
        .map(|g| g.origins.iter().filter(|o| *o != origin).cloned().collect())
        .unwrap_or_default()
}
