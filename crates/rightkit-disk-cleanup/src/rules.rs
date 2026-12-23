//! Declarative, report-only cleanup rules.
//!
//! This module deliberately does not inspect the filesystem or processes.  A
//! scanner supplies `ScanMetadata`; rule evaluation turns that evidence into
//! a finding.  Missing evidence is represented as `None` and is never treated
//! as permission to clean anything.

use serde::{Deserialize, Serialize};

pub const RULE_SCHEMA_VERSION: u32 = 1;

/// Process/use state used by the report and cleanup safety boundary.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Liveness {
    InUse,
    NotInUse,
    #[default]
    Unknown,
}

/// Risk is intentionally conservative.  `Explanation` is informational and
/// has no cleanup action; every actionable initial rule is `Review`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    #[default]
    Review,
    Explanation,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupRoute {
    Trash,
    OwnerTool,
    Simctl,
    None,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Measurement {
    CloneAwareUniqueBytes,
    AttributedAllocation,
    LogicalBytes,
    ExplanationOnly,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnershipCheck {
    ExactPath,
    ChromeCloneDirectory,
    OwnerToolState,
    AppBundleBackup,
    InstalledAppHistory,
    AppManaged,
    ExplanationOnly,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeScope {
    AnyMountedLocal,
    StartupVolume,
    ExternalVolume,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathState {
    Present,
    Absent,
    Inaccessible,
    #[default]
    Unknown,
}

/// Named evidence fields keep rules declarative while making every safety
/// prerequisite auditable in JSON.  A missing boolean is unknown.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKey {
    VolumeMounted,
    PathPresent,
    InspectionComplete,
    OwnershipConfirmed,
    NoProtectedDescendant,
    NoSourceRepository,
    NoUserData,
    NoCloudPlaceholder,
    LivenessNotInUse,
    AgeThresholdMet,
    ChromeFamilyStopped,
    ActiveResidentsStopped,
    OwnerStateComplete,
    SourceRootConfirmedAbsent,
    OwnerLeaseInactive,
    GeneratorStopped,
    ReplacementNewer,
    ModelCacheRedownloadable,
    AppNotInstalled,
    AppProcessStopped,
    InventoryComplete,
    SimulatorNotInUse,
}

/// The scan contract is data-only.  `Option<bool>` is important: false means
/// measured absence, while None means unavailable evidence.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ScanMetadata {
    pub path: String,
    #[serde(default)]
    pub volume_id: Option<String>,
    #[serde(default)]
    pub is_startup_volume: Option<bool>,
    #[serde(default)]
    pub is_external_volume: Option<bool>,
    #[serde(default)]
    pub volume_mounted: Option<bool>,
    #[serde(default)]
    pub path_state: PathState,
    #[serde(default)]
    pub age_days: Option<u64>,
    #[serde(default)]
    pub logical_bytes: Option<u64>,
    #[serde(default)]
    pub attributed_bytes: Option<u64>,
    #[serde(default)]
    pub unique_bytes: Option<u64>,
    /// Bounds supplied by the scanner.  The rule layer never invents a
    /// reclaim value from logical or attributed bytes.
    #[serde(default)]
    pub deletion_estimate_lower: Option<u64>,
    #[serde(default)]
    pub deletion_estimate_upper: Option<u64>,
    #[serde(default)]
    pub liveness: Liveness,
    #[serde(default)]
    pub evidence: ScanEvidence,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ScanEvidence {
    #[serde(default)]
    pub inspection_complete: Option<bool>,
    #[serde(default)]
    pub ownership_confirmed: Option<bool>,
    #[serde(default)]
    pub protected_descendant: Option<bool>,
    #[serde(default)]
    pub source_repository: Option<bool>,
    #[serde(default)]
    pub user_data: Option<bool>,
    #[serde(default)]
    pub cloud_placeholder: Option<bool>,
    #[serde(default)]
    pub chrome_family_running: Option<bool>,
    #[serde(default)]
    pub active_residents: Option<bool>,
    #[serde(default)]
    pub owner_state_complete: Option<bool>,
    #[serde(default)]
    pub source_root_exists: Option<bool>,
    #[serde(default)]
    pub owner_lease_active: Option<bool>,
    #[serde(default)]
    pub generating_tool_running: Option<bool>,
    #[serde(default)]
    pub replacement_newer: Option<bool>,
    #[serde(default)]
    pub model_cache_redownloadable: Option<bool>,
    #[serde(default)]
    pub app_installed: Option<bool>,
    #[serde(default)]
    pub app_process_running: Option<bool>,
    #[serde(default)]
    pub inventory_complete: Option<bool>,
    #[serde(default)]
    pub simulator_in_use: Option<bool>,
}

/// Short names used by storage adapters that keep scan rows and liveness
/// evidence in separate records.
pub type ScanReport = ScanMetadata;
pub type Evidence = ScanEvidence;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Rule {
    pub schema_version: u32,
    pub rule_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub path_patterns: Vec<String>,
    #[serde(default)]
    pub volumes: Vec<VolumeScope>,
    pub ownership: OwnershipCheck,
    /// Liveness-specific evidence, kept separate from general eligibility.
    #[serde(default)]
    pub liveness: Vec<EvidenceKey>,
    #[serde(default)]
    pub eligibility: Vec<EvidenceKey>,
    #[serde(default)]
    pub age_threshold_days: Option<u64>,
    pub measurement: Measurement,
    pub route: CleanupRoute,
    #[serde(default)]
    pub route_detail: Option<String>,
    #[serde(default)]
    pub risk: Risk,
    #[serde(default = "default_report_only")]
    pub report_only: bool,
    #[serde(default)]
    pub explanation: Option<String>,
}

fn default_report_only() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RulePack {
    pub schema_version: u32,
    pub rule_pack_version: u32,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Finding {
    pub id: String,
    pub rule_id: String,
    pub rule_version: u32,
    pub path: String,
    #[serde(default)]
    pub volume_id: Option<String>,
    pub liveness: Liveness,
    pub risk: Risk,
    pub route: CleanupRoute,
    pub eligible: bool,
    pub reasons: Vec<String>,
    /// Names of evidence signals that were unavailable (None) for this row.
    /// Non-empty means the finding is report-only because of missing data.
    #[serde(default)]
    pub unknown_signals: Vec<String>,
    #[serde(default)]
    pub explanation: Option<String>,
    #[serde(default)]
    pub route_detail: Option<String>,
    pub logical_bytes: Option<u64>,
    pub attributed_bytes: Option<u64>,
    pub unique_bytes: Option<u64>,
    /// Reported as an estimate only; apply is outside this report-only module.
    pub deletion_estimate_lower: Option<u64>,
    pub deletion_estimate_upper: Option<u64>,
}

impl RulePack {
    /// Static consistency check of a rule pack.  Returns human-readable
    /// problems; an empty list means the pack is structurally safe.
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.schema_version != RULE_SCHEMA_VERSION {
            problems.push(format!("pack schema_version {}", self.schema_version));
        }
        let mut seen = std::collections::BTreeSet::new();
        for rule in &self.rules {
            if !seen.insert(rule.id.clone()) {
                problems.push(format!("{}: duplicate rule id", rule.id));
            }
            problems.extend(rule.validate());
        }
        problems
    }
}

impl Rule {
    /// A rule can only ever make a row cleanup-eligible when it has a route,
    /// a measurement and review-class risk.
    pub fn is_actionable(&self) -> bool {
        self.route != CleanupRoute::None
            && self.measurement != Measurement::ExplanationOnly
            && self.risk != Risk::Explanation
    }

    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        let id = &self.id;
        if self.schema_version != RULE_SCHEMA_VERSION {
            p.push(format!("{id}: schema_version {}", self.schema_version));
        }
        if !self.report_only {
            p.push(format!("{id}: report_only must stay true"));
        }
        if self.is_actionable() {
            if self.path_patterns.is_empty() {
                p.push(format!("{id}: actionable rule has no path patterns"));
            }
            for pattern in &self.path_patterns {
                let norm = normalize_path(pattern);
                let first = norm.split('/').next().unwrap_or("");
                if !pattern.starts_with('/') || first.is_empty() || first.contains(['*', '?']) {
                    p.push(format!(
                        "{id}: pattern must be absolute with literal root: {pattern}"
                    ));
                }
                if normalize_path(pattern).split('/').any(|s| s == "..") {
                    p.push(format!("{id}: pattern contains ..: {pattern}"));
                }
            }
            if self.ownership == OwnershipCheck::ExplanationOnly {
                p.push(format!("{id}: actionable rule needs an ownership check"));
            }
            if !self.liveness.contains(&EvidenceKey::LivenessNotInUse) {
                p.push(format!("{id}: liveness must include liveness_not_in_use"));
            }
            if self.age_threshold_days.is_none() {
                p.push(format!("{id}: actionable rule needs age_threshold_days"));
            }
            if self.risk != Risk::Review {
                p.push(format!("{id}: actionable risk must be review"));
            }
        } else {
            if self.risk != Risk::Explanation {
                p.push(format!(
                    "{id}: non-actionable rule must have risk explanation"
                ));
            }
            if self.route != CleanupRoute::None || self.measurement != Measurement::ExplanationOnly
            {
                p.push(format!(
                    "{id}: explanation rule needs route none and explanation_only"
                ));
            }
            if !self.path_patterns.is_empty() {
                p.push(format!("{id}: explanation rule must not match paths"));
            }
            if self
                .explanation
                .as_deref()
                .is_none_or(|t| t.trim().is_empty())
            {
                p.push(format!("{id}: explanation text missing"));
            }
        }
        p
    }

    /// Return a finding only when path patterns and known volume scope match.
    /// Anything unknown, contradictory, in use, incomplete, placeholder or
    /// protected stays report-only with a specific reason.
    pub fn evaluate(&self, scan: &ScanMetadata) -> Option<Finding> {
        // Explanation rules describe non-file resources (swap, snapshots,
        // app-managed media) and never attach to filesystem rows.
        if self.path_patterns.is_empty() {
            return None;
        }
        if !self
            .path_patterns
            .iter()
            .any(|pattern| path_matches(pattern, &scan.path))
        {
            return None;
        }
        if !volume_matches(&self.volumes, scan) {
            return None;
        }

        let liveness = effective_liveness(scan);
        let mut out = Outcome::default();

        if !self.is_actionable() {
            out.note("not_actionable:explanation_only".to_string());
        } else {
            // Rule-declared requirements first, then the unconditional
            // baseline; every signal is judged so all unknowns are listed.
            for key in self.liveness.iter().chain(self.eligibility.iter()) {
                out.judge(*key, self, scan, liveness);
            }
            for key in [
                EvidenceKey::VolumeMounted,
                EvidenceKey::PathPresent,
                EvidenceKey::InspectionComplete,
                EvidenceKey::OwnershipConfirmed,
                EvidenceKey::NoProtectedDescendant,
                EvidenceKey::NoSourceRepository,
                EvidenceKey::NoUserData,
                EvidenceKey::NoCloudPlaceholder,
                EvidenceKey::LivenessNotInUse,
            ] {
                out.judge(key, self, scan, liveness);
            }
            if self.age_threshold_days.is_some() {
                out.judge(EvidenceKey::AgeThresholdMet, self, scan, liveness);
            }

            // Volume scope and identity.
            match scope_state(&self.volumes, scan) {
                Some(true) => {}
                Some(false) => out.note("evidence_failed:volume_scope".to_string()),
                None => {
                    out.unknown.push("volume_scope".to_string());
                    out.note(format!(
                        "evidence_unknown:volume_scope:{}",
                        scope_unknowns(&self.volumes, scan)
                    ));
                }
            }
            if scan.is_startup_volume == Some(true) && scan.is_external_volume == Some(true) {
                out.note("evidence_conflict:volume_startup_and_external".to_string());
            }
            if scan
                .volume_id
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
            {
                out.unknown.push("volume_id".to_string());
                out.note("evidence_unknown:volume_id".to_string());
            }

            // Path shape: relative or traversing paths are never actionable.
            if let Some(problem) = path_problem(&scan.path) {
                out.note(format!("path_not_canonical:{problem}"));
            }

            // Contradictions between the scanner's liveness and its signals.
            if scan.liveness == Liveness::NotInUse {
                let e = &scan.evidence;
                for (name, value) in [
                    ("chrome_family_running", e.chrome_family_running),
                    ("active_residents", e.active_residents),
                    ("generating_tool_running", e.generating_tool_running),
                    ("app_process_running", e.app_process_running),
                    ("simulator_in_use", e.simulator_in_use),
                    ("owner_lease_active", e.owner_lease_active),
                ] {
                    if value == Some(true) {
                        out.note(format!("evidence_conflict:not_in_use_but_{name}"));
                    }
                }
            }
            if scan.evidence.replacement_newer == Some(true)
                && scan.evidence.app_installed == Some(false)
            {
                out.note("evidence_conflict:replacement_newer_but_app_not_installed".to_string());
            }

            // The size the rule measures must be known.
            let (size, name) = match self.measurement {
                Measurement::CloneAwareUniqueBytes => (scan.unique_bytes, "unique_bytes"),
                Measurement::AttributedAllocation => (scan.attributed_bytes, "attributed_bytes"),
                Measurement::LogicalBytes => (scan.logical_bytes, "logical_bytes"),
                Measurement::ExplanationOnly => (None, "explanation_only"),
            };
            if size.is_none() {
                out.unknown.push(name.to_string());
                out.note(format!("size_unknown:{name}"));
            }
        }

        // Inverted reclaim bounds are reported as unknown, never shown.
        let (mut lower, mut upper) = (scan.deletion_estimate_lower, scan.deletion_estimate_upper);
        if let (Some(l), Some(u)) = (lower, upper)
            && l > u
        {
            lower = None;
            upper = None;
            out.note("estimate_inconsistent:lower_exceeds_upper".to_string());
        }

        let eligible = out.ok && self.is_actionable();
        let mut reasons = out.reasons;
        if !eligible && reasons.is_empty() {
            reasons.push("report_only".to_string());
        }
        let mut unknown_signals = out.unknown;
        unknown_signals.sort();
        unknown_signals.dedup();

        Some(Finding {
            id: stable_finding_id(&self.id, &scan.path),
            rule_id: self.id.clone(),
            rule_version: self.rule_version,
            path: scan.path.clone(),
            volume_id: scan.volume_id.clone(),
            liveness,
            risk: self.risk,
            route: self.route,
            eligible,
            reasons,
            unknown_signals,
            explanation: self.explanation.clone(),
            route_detail: self.route_detail.clone(),
            logical_bytes: scan.logical_bytes,
            attributed_bytes: scan.attributed_bytes,
            unique_bytes: scan.unique_bytes,
            deletion_estimate_lower: lower,
            deletion_estimate_upper: upper,
        })
    }
}

struct Outcome {
    ok: bool,
    reasons: Vec<String>,
    unknown: Vec<String>,
    evaluated: Vec<EvidenceKey>,
}

impl Default for Outcome {
    fn default() -> Self {
        Self {
            ok: true,
            reasons: Vec::new(),
            unknown: Vec::new(),
            evaluated: Vec::new(),
        }
    }
}

impl Outcome {
    fn note(&mut self, reason: String) {
        self.ok = false;
        if !self.reasons.contains(&reason) {
            self.reasons.push(reason);
        }
    }

    fn judge(&mut self, key: EvidenceKey, rule: &Rule, scan: &ScanMetadata, liveness: Liveness) {
        if self.evaluated.contains(&key) {
            return;
        }
        self.evaluated.push(key);
        let name = evidence_name(key);
        if key == EvidenceKey::AgeThresholdMet && rule.age_threshold_days.is_none() {
            self.note("rule_invalid:age_threshold_missing".to_string());
            return;
        }
        match evidence(key, rule, scan, liveness) {
            Some(true) => {}
            Some(false) => {
                if key == EvidenceKey::AgeThresholdMet {
                    self.note(format!(
                        "age_below_threshold:{}<{}",
                        scan.age_days.unwrap_or(0),
                        rule.age_threshold_days.unwrap_or(0)
                    ));
                } else if name.starts_with("no_") {
                    self.note(format!("protected:{name}"));
                } else {
                    self.note(format!("evidence_failed:{name}"));
                }
            }
            None => {
                self.unknown.push(name.to_string());
                self.note(format!(
                    "evidence_unknown:{name}{}",
                    unknown_cause(key, scan)
                ));
            }
        }
    }
}

fn unknown_cause(key: EvidenceKey, scan: &ScanMetadata) -> String {
    match key {
        EvidenceKey::PathPresent if scan.path_state == PathState::Inaccessible => {
            ":path_inaccessible".into()
        }
        EvidenceKey::PathPresent => ":path_state_unknown".into(),
        EvidenceKey::LivenessNotInUse => format!(":{}", liveness_cause(scan)),
        EvidenceKey::AgeThresholdMet => ":age_days".into(),
        _ => String::new(),
    }
}

fn liveness_cause(scan: &ScanMetadata) -> &'static str {
    if scan.volume_mounted == Some(false) {
        "volume_not_mounted"
    } else if scan.volume_mounted.is_none() {
        "volume_mounted_unknown"
    } else if scan.path_state == PathState::Inaccessible {
        "path_inaccessible"
    } else if scan.path_state == PathState::Absent {
        "path_absent"
    } else if scan.path_state == PathState::Unknown {
        "path_state_unknown"
    } else if scan.evidence.inspection_complete != Some(true) {
        "inspection_incomplete_or_unknown"
    } else {
        "scanner_liveness_not_reported"
    }
}

/// Evaluate every rule against one explicitly supplied scan row.
pub fn detect(rules: &[Rule], scan: &ScanMetadata) -> Vec<Finding> {
    rules
        .iter()
        .filter_map(|rule| rule.evaluate(scan))
        .collect()
}

/// Adapter entry point for storage implementations that receive evidence as
/// a separate value.  It still only evaluates supplied data.
pub fn evaluate_scan(rules: &[Rule], scan: &ScanReport, evidence: &Evidence) -> Vec<Finding> {
    let mut row = scan.clone();
    row.evidence = evidence.clone();
    detect(rules, &row)
}

/// Evaluate a batch of explicitly supplied scan rows.  Output is sorted by
/// finding id and is independent of input order.  Rows that produce the same
/// id but differ in content are merged conservatively into one ineligible
/// finding.  No filesystem or process inspection happens here.
pub fn evaluate_all(rules: &[Rule], scans: &[ScanMetadata]) -> Vec<Finding> {
    let mut groups: std::collections::BTreeMap<String, Vec<(bool, String, Finding)>> =
        std::collections::BTreeMap::new();
    for finding in scans.iter().flat_map(|scan| detect(rules, scan)) {
        let json = serde_json::to_string(&finding).unwrap_or_default();
        groups
            .entry(finding.id.clone())
            .or_default()
            .push((finding.eligible, json, finding));
    }
    groups
        .into_values()
        .map(|mut group| {
            group.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            let differs = group.iter().any(|g| g.1 != group[0].1);
            let mut pick = group.swap_remove(0).2;
            if differs {
                pick.eligible = false;
                let reason = "evidence_conflict:duplicate_scan_rows".to_string();
                if !pick.reasons.contains(&reason) {
                    pick.reasons.push(reason);
                }
            }
            pick
        })
        .collect()
}

/// Stable across runs and independent of process order.  FNV-1a is used only
/// as a compact identifier; it is not a security or content-integrity hash.
/// Separators and `.`/empty segments are normalised; case is preserved and a
/// leading separator is kept so absolute and relative paths differ.
pub fn stable_finding_id(rule_id: &str, path: &str) -> String {
    let lead = if path.starts_with('/') || path.starts_with('\\') {
        "/"
    } else {
        ""
    };
    let key = format!("{}\0{}{}", rule_id, lead, normalize_path(path));
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("finding:{rule_id}:{hash:016x}")
}

fn effective_liveness(scan: &ScanMetadata) -> Liveness {
    // An observed in-use state is never discarded.
    if scan.liveness == Liveness::InUse {
        return Liveness::InUse;
    }
    if scan.volume_mounted != Some(true)
        || scan.path_state == PathState::Inaccessible
        || scan.path_state == PathState::Unknown
        || scan.path_state == PathState::Absent
        || scan.evidence.inspection_complete != Some(true)
    {
        Liveness::Unknown
    } else {
        scan.liveness
    }
}

/// A row is in scope unless a scope flag is known to exclude it.
fn volume_matches(scopes: &[VolumeScope], scan: &ScanMetadata) -> bool {
    scopes.is_empty() || scopes.iter().any(|s| scope_flag(*s, scan) != Some(false))
}

fn scope_flag(scope: VolumeScope, scan: &ScanMetadata) -> Option<bool> {
    match scope {
        VolumeScope::AnyMountedLocal => Some(true),
        VolumeScope::StartupVolume => scan.is_startup_volume,
        VolumeScope::ExternalVolume => scan.is_external_volume,
    }
}

/// Some(true) only when a declared scope is positively confirmed.
fn scope_state(scopes: &[VolumeScope], scan: &ScanMetadata) -> Option<bool> {
    if scopes.is_empty() {
        return Some(true);
    }
    let flags: Vec<Option<bool>> = scopes.iter().map(|s| scope_flag(*s, scan)).collect();
    if flags.contains(&Some(true)) {
        Some(true)
    } else if flags.contains(&None) {
        None
    } else {
        Some(false)
    }
}

fn scope_unknowns(scopes: &[VolumeScope], scan: &ScanMetadata) -> String {
    let mut names: Vec<&str> = scopes
        .iter()
        .filter(|s| scope_flag(**s, scan).is_none())
        .map(|s| match s {
            VolumeScope::StartupVolume => "is_startup_volume",
            VolumeScope::ExternalVolume => "is_external_volume",
            VolumeScope::AnyMountedLocal => "any_mounted_local",
        })
        .collect();
    names.sort();
    names.dedup();
    names.join(",")
}

fn path_problem(path: &str) -> Option<&'static str> {
    let bytes = path.as_bytes();
    let absolute = matches!(bytes.first(), Some(b'/') | Some(b'\\'))
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':');
    if path.trim().is_empty() {
        Some("empty")
    } else if !absolute {
        Some("relative")
    } else if path.replace('\\', "/").split('/').any(|p| p == "..") {
        Some("parent_traversal")
    } else {
        None
    }
}

fn evidence(
    key: EvidenceKey,
    rule: &Rule,
    scan: &ScanMetadata,
    liveness: Liveness,
) -> Option<bool> {
    Some(match key {
        EvidenceKey::VolumeMounted => scan.volume_mounted?,
        EvidenceKey::PathPresent => match scan.path_state {
            PathState::Present => true,
            PathState::Absent => false,
            PathState::Inaccessible | PathState::Unknown => return None,
        },
        EvidenceKey::InspectionComplete => scan.evidence.inspection_complete?,
        EvidenceKey::OwnershipConfirmed => scan.evidence.ownership_confirmed?,
        EvidenceKey::NoProtectedDescendant => !scan.evidence.protected_descendant?,
        EvidenceKey::NoSourceRepository => !scan.evidence.source_repository?,
        EvidenceKey::NoUserData => !scan.evidence.user_data?,
        EvidenceKey::NoCloudPlaceholder => !scan.evidence.cloud_placeholder?,
        EvidenceKey::LivenessNotInUse => match liveness {
            Liveness::NotInUse => true,
            Liveness::InUse => false,
            Liveness::Unknown => return None,
        },
        EvidenceKey::AgeThresholdMet => scan.age_days? >= rule.age_threshold_days?,
        EvidenceKey::ChromeFamilyStopped => !scan.evidence.chrome_family_running?,
        EvidenceKey::ActiveResidentsStopped => !scan.evidence.active_residents?,
        EvidenceKey::OwnerStateComplete => scan.evidence.owner_state_complete?,
        EvidenceKey::SourceRootConfirmedAbsent => !scan.evidence.source_root_exists?,
        EvidenceKey::OwnerLeaseInactive => !scan.evidence.owner_lease_active?,
        EvidenceKey::GeneratorStopped => !scan.evidence.generating_tool_running?,
        EvidenceKey::ReplacementNewer => scan.evidence.replacement_newer?,
        EvidenceKey::ModelCacheRedownloadable => scan.evidence.model_cache_redownloadable?,
        EvidenceKey::AppNotInstalled => !scan.evidence.app_installed?,
        EvidenceKey::AppProcessStopped => !scan.evidence.app_process_running?,
        EvidenceKey::InventoryComplete => scan.evidence.inventory_complete?,
        EvidenceKey::SimulatorNotInUse => !scan.evidence.simulator_in_use?,
    })
}

fn evidence_name(key: EvidenceKey) -> &'static str {
    match key {
        EvidenceKey::VolumeMounted => "volume_mounted",
        EvidenceKey::PathPresent => "path_present",
        EvidenceKey::InspectionComplete => "inspection_complete",
        EvidenceKey::OwnershipConfirmed => "ownership_confirmed",
        EvidenceKey::NoProtectedDescendant => "no_protected_descendant",
        EvidenceKey::NoSourceRepository => "no_source_repository",
        EvidenceKey::NoUserData => "no_user_data",
        EvidenceKey::NoCloudPlaceholder => "no_cloud_placeholder",
        EvidenceKey::LivenessNotInUse => "liveness_not_in_use",
        EvidenceKey::AgeThresholdMet => "age_threshold_met",
        EvidenceKey::ChromeFamilyStopped => "chrome_family_stopped",
        EvidenceKey::ActiveResidentsStopped => "active_residents_stopped",
        EvidenceKey::OwnerStateComplete => "owner_state_complete",
        EvidenceKey::SourceRootConfirmedAbsent => "source_root_confirmed_absent",
        EvidenceKey::OwnerLeaseInactive => "owner_lease_inactive",
        EvidenceKey::GeneratorStopped => "generator_stopped",
        EvidenceKey::ReplacementNewer => "replacement_newer",
        EvidenceKey::ModelCacheRedownloadable => "model_cache_redownloadable",
        EvidenceKey::AppNotInstalled => "app_not_installed",
        EvidenceKey::AppProcessStopped => "app_process_stopped",
        EvidenceKey::InventoryComplete => "inventory_complete",
        EvidenceKey::SimulatorNotInUse => "simulator_not_in_use",
    }
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Segment-wise, case-insensitive glob match (macOS and Windows volumes are
/// case-insensitive by default; over-matching only produces a gated report
/// row).  `*`/`?` never cross a separator, so `/a/b*` does not match
/// `/a/bc/d`, and a trailing `**` requires at least one more segment so the
/// rule root itself is never selected.
fn path_matches(pattern: &str, path: &str) -> bool {
    let pattern = normalize_path(pattern).to_lowercase();
    let path = normalize_path(path).to_lowercase();
    if pattern.is_empty() || path.is_empty() {
        return false;
    }
    let pattern_parts: Vec<&str> = pattern.split('/').collect();
    let path_parts: Vec<&str> = path.split('/').collect();
    match_parts(&pattern_parts, &path_parts)
}

fn match_parts(pattern: &[&str], path: &[&str]) -> bool {
    match (pattern.first(), path.first()) {
        (None, None) => true,
        (Some(&"**"), _) if pattern.len() == 1 => !path.is_empty(),
        (Some(&"**"), _) => {
            match_parts(&pattern[1..], path)
                || (!path.is_empty() && match_parts(pattern, &path[1..]))
        }
        (Some(part), Some(value)) => {
            segment_matches(part, value) && match_parts(&pattern[1..], &path[1..])
        }
        _ => false,
    }
}

fn segment_matches(pattern: &str, value: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let v: Vec<char> = value.chars().collect();
    let mut table = vec![vec![false; v.len() + 1]; p.len() + 1];
    table[0][0] = true;
    for i in 0..p.len() {
        for j in 0..=v.len() {
            if !table[i][j] {
                continue;
            }
            if p[i] == '*' {
                table[i + 1][j] = true;
                if j < v.len() {
                    table[i][j + 1] = true;
                }
            } else if p[i] == '?' {
                if j < v.len() {
                    table[i + 1][j + 1] = true;
                }
            } else if j < v.len() && p[i] == v[j] {
                table[i + 1][j + 1] = true;
            }
        }
    }
    table[p.len()][v.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chrome_rule() -> Rule {
        Rule {
            schema_version: 1,
            rule_version: 1,
            id: "chrome-signing-copies".into(),
            name: "Chrome signing copies".into(),
            path_patterns: vec!["/private/var/folders/**/code_sign_clone.*".into()],
            volumes: vec![VolumeScope::AnyMountedLocal],
            ownership: OwnershipCheck::ChromeCloneDirectory,
            liveness: vec![
                EvidenceKey::ChromeFamilyStopped,
                EvidenceKey::LivenessNotInUse,
            ],
            eligibility: vec![],
            age_threshold_days: Some(1),
            measurement: Measurement::CloneAwareUniqueBytes,
            route: CleanupRoute::Trash,
            route_detail: None,
            risk: Risk::Review,
            report_only: true,
            explanation: None,
        }
    }

    fn scan(path: &str) -> ScanMetadata {
        ScanMetadata {
            path: path.into(),
            volume_id: Some("volume".into()),
            volume_mounted: Some(true),
            path_state: PathState::Present,
            liveness: Liveness::NotInUse,
            age_days: Some(100),
            unique_bytes: Some(1),
            attributed_bytes: Some(1),
            logical_bytes: Some(1),
            evidence: ScanEvidence {
                inspection_complete: Some(true),
                ownership_confirmed: Some(true),
                protected_descendant: Some(false),
                source_repository: Some(false),
                user_data: Some(false),
                cloud_placeholder: Some(false),
                chrome_family_running: Some(false),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn running_item_is_reported_but_ineligible() {
        let mut item = scan("/private/var/folders/x/code_sign_clone.1");
        item.evidence.chrome_family_running = Some(true);
        item.liveness = Liveness::InUse;
        let finding = chrome_rule().evaluate(&item).expect("pattern matches");
        assert!(!finding.eligible);
    }

    #[test]
    fn unknown_item_is_reported_but_ineligible() {
        let mut item = scan("/private/var/folders/x/code_sign_clone.1");
        item.evidence.inspection_complete = None;
        let finding = chrome_rule().evaluate(&item).expect("pattern matches");
        assert_eq!(finding.liveness, Liveness::Unknown);
        assert!(!finding.eligible);
    }

    #[test]
    fn app_backup_requires_newer_replacement() {
        let rule = Rule {
            id: "obsolete-app-backups".into(),
            name: "Obsolete app backups".into(),
            schema_version: 1,
            rule_version: 1,
            path_patterns: vec!["/Applications/*.app.prev-*".into()],
            volumes: vec![VolumeScope::StartupVolume],
            ownership: OwnershipCheck::AppBundleBackup,
            liveness: vec![
                EvidenceKey::AppProcessStopped,
                EvidenceKey::LivenessNotInUse,
            ],
            eligibility: vec![EvidenceKey::ReplacementNewer],
            age_threshold_days: Some(1),
            measurement: Measurement::AttributedAllocation,
            route: CleanupRoute::Trash,
            route_detail: None,
            risk: Risk::Review,
            report_only: true,
            explanation: None,
        };
        let mut item = scan("/Applications/Tool.app.prev-1");
        item.is_startup_volume = Some(true);
        item.evidence.app_process_running = Some(false);
        item.evidence.replacement_newer = Some(false);
        assert!(!rule.evaluate(&item).unwrap().eligible);
        item.evidence.replacement_newer = Some(true);
        assert!(rule.evaluate(&item).unwrap().eligible);
    }
}

#[cfg(test)]
mod evidence_tests {
    // Table-driven evidence tests for every rule family in rules/initial.json.
    // Pure data in, findings out: no filesystem, process or clock access.
    // `Option::None` always means "unknown"; nothing here invents a value the
    // scanner would not have supplied.

    use super::*;

    type Mutator = fn(&mut ScanMetadata);

    fn m(f: Mutator) -> Mutator {
        f
    }

    fn pack() -> RulePack {
        serde_json::from_str(include_str!("../rules/initial.json")).expect("pack parses")
    }

    fn rule(id: &str) -> Rule {
        pack()
            .rules
            .into_iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("missing rule {id}"))
    }

    fn actionable_ids() -> Vec<String> {
        pack()
            .rules
            .iter()
            .filter(|r| r.is_actionable())
            .map(|r| r.id.clone())
            .collect()
    }

    fn key_name(key: EvidenceKey) -> String {
        serde_json::to_value(key)
            .unwrap()
            .as_str()
            .unwrap()
            .to_string()
    }

    /// A representative in-scope path for each rule family.
    fn sample_path(id: &str) -> &'static str {
        match id {
            "chrome-signing-copies" => {
                "/private/var/folders/ab/T/com.google.Chrome.code_sign_clone/code_sign_clone.123"
            }
            "orphan-build-workspaces" => "/Volumes/Ext/.rightkit-managed/workspaces/job1",
            "stale-build-temp" => "/Volumes/Ext/.build-home/x/tmp123",
            "stale-graph-index" => "/Volumes/Ext/proj/.graph/a.bin",
            "agent-temp-model-cache" => "/Volumes/Ext/u/.cache/huggingface/model.bin",
            "workspace-trash" => "/Volumes/Ext/.workspace-trash/a",
            "obsolete-app-backups" => "/Applications/Tool.app.prev-1",
            "xcode-artifacts" => "/Users/u/Library/Developer/Xcode/iOS DeviceSupport/17.0",
            "app-leftovers" => "/Users/u/Library/Caches/com.example.gone",
            other => panic!("no sample for {other}"),
        }
    }

    /// Every signal the rule consults is set to its satisfied value; sizes and
    /// age are known.  Signals the rule does not consult stay unknown (None), so
    /// the baseline proves rules do not depend on unrelated signals.
    fn clean(id: &str) -> ScanMetadata {
        let r = rule(id);
        let mut scan = ScanMetadata {
            path: sample_path(id).to_string(),
            volume_id: Some("vol-1".into()),
            volume_mounted: Some(true),
            path_state: PathState::Present,
            age_days: Some(400),
            logical_bytes: Some(10),
            attributed_bytes: Some(20),
            unique_bytes: Some(5),
            liveness: Liveness::NotInUse,
            evidence: ScanEvidence {
                inspection_complete: Some(true),
                ownership_confirmed: Some(true),
                protected_descendant: Some(false),
                source_repository: Some(false),
                user_data: Some(false),
                cloud_placeholder: Some(false),
                ..Default::default()
            },
            ..Default::default()
        };
        if r.volumes.contains(&VolumeScope::ExternalVolume) {
            scan.is_external_volume = Some(true);
            scan.is_startup_volume = Some(false);
        }
        if r.volumes.contains(&VolumeScope::StartupVolume) {
            scan.is_startup_volume = Some(true);
            scan.is_external_volume = Some(false);
        }
        for key in r.liveness.iter().chain(r.eligibility.iter()) {
            set_signal(&mut scan, &key_name(*key), Some(true));
        }
        scan
    }

    /// `satisfied`: Some(true) = requirement met, Some(false) = measured failure,
    /// None = unknown.
    fn set_signal(scan: &mut ScanMetadata, name: &str, satisfied: Option<bool>) {
        let inv = satisfied.map(|v| !v);
        let e = &mut scan.evidence;
        match name {
            "liveness_not_in_use" => {
                scan.liveness = match satisfied {
                    Some(true) => Liveness::NotInUse,
                    Some(false) => Liveness::InUse,
                    None => Liveness::Unknown,
                }
            }
            "chrome_family_stopped" => e.chrome_family_running = inv,
            "active_residents_stopped" => e.active_residents = inv,
            "owner_state_complete" => e.owner_state_complete = satisfied,
            "source_root_confirmed_absent" => e.source_root_exists = inv,
            "owner_lease_inactive" => e.owner_lease_active = inv,
            "generator_stopped" => e.generating_tool_running = inv,
            "replacement_newer" => e.replacement_newer = satisfied,
            "model_cache_redownloadable" => e.model_cache_redownloadable = satisfied,
            "app_not_installed" => e.app_installed = inv,
            "app_process_stopped" => e.app_process_running = inv,
            "inventory_complete" => e.inventory_complete = satisfied,
            "simulator_not_in_use" => e.simulator_in_use = inv,
            other => panic!("unmapped signal {other}"),
        }
    }

    fn eval(id: &str, scan: &ScanMetadata) -> Option<Finding> {
        rule(id).evaluate(scan)
    }

    fn has(f: &Finding, needle: &str) -> bool {
        f.reasons
            .iter()
            .any(|r| r == needle || r.starts_with(needle))
    }

    #[test]
    fn pack_is_structurally_safe_and_report_only() {
        let p = pack();
        assert_eq!(p.validate(), Vec::<String>::new());
        assert!(p.rules.iter().all(|r| r.report_only));
        assert_eq!(actionable_ids().len(), 9);
        assert_eq!(p.rules.len(), 12);
    }

    #[test]
    fn explanation_rules_never_attach_or_become_eligible() {
        for r in pack().rules.iter().filter(|r| !r.is_actionable()) {
            assert_eq!(r.risk, Risk::Explanation, "{}", r.id);
            assert_eq!(r.route, CleanupRoute::None, "{}", r.id);
            assert!(r.explanation.as_deref().is_some_and(|t| !t.is_empty()));
            for path in ["/", "/Volumes/Ext/x", "/Users/u/Library/Caches/x"] {
                let scan = ScanMetadata {
                    path: path.into(),
                    ..Default::default()
                };
                assert!(r.evaluate(&scan).is_none(), "{} matched {path}", r.id);
            }
        }
    }

    #[test]
    fn fully_evidenced_rows_are_the_only_eligible_rows() {
        for id in actionable_ids() {
            let f = eval(&id, &clean(&id)).unwrap_or_else(|| panic!("{id}: no finding"));
            assert!(f.eligible, "{id}: {:?}", f.reasons);
            assert!(f.reasons.is_empty(), "{id}: {:?}", f.reasons);
            assert!(f.unknown_signals.is_empty());
            assert_eq!(f.liveness, Liveness::NotInUse);
        }
    }

    #[test]
    fn every_declared_requirement_unknown_failed_or_in_use_blocks() {
        for id in actionable_ids() {
            let r = rule(&id);
            let keys: Vec<String> = r
                .liveness
                .iter()
                .chain(r.eligibility.iter())
                .map(|k| key_name(*k))
                .collect();
            assert!(!keys.is_empty(), "{id}");
            for key in keys {
                // Unknown: names the missing signal.
                let mut scan = clean(&id);
                set_signal(&mut scan, &key, None);
                let f = eval(&id, &scan).unwrap();
                assert!(!f.eligible, "{id}/{key} unknown");
                assert!(
                    has(&f, &format!("evidence_unknown:{key}")),
                    "{id}/{key}: {:?}",
                    f.reasons
                );
                assert!(
                    f.unknown_signals.contains(&key),
                    "{id}/{key}: {:?}",
                    f.unknown_signals
                );
                if key == "liveness_not_in_use" {
                    assert_eq!(f.liveness, Liveness::Unknown);
                    assert!(
                        f.reasons
                            .iter()
                            .any(|r| r.contains("scanner_liveness_not_reported"))
                    );
                }

                // Measured failure: ineligible, not reported as unknown.
                let mut scan = clean(&id);
                set_signal(&mut scan, &key, Some(false));
                let f = eval(&id, &scan).unwrap();
                assert!(!f.eligible, "{id}/{key} failed");
                assert!(
                    has(&f, &format!("evidence_failed:{key}")),
                    "{id}/{key}: {:?}",
                    f.reasons
                );
                assert!(!f.unknown_signals.contains(&key));
            }
        }
    }

    #[test]
    fn baseline_protections_apply_to_every_rule() {
        let table: Vec<(&str, Mutator, &str, bool)> = vec![
            (
                "volume unknown",
                m(|s| s.volume_mounted = None),
                "evidence_unknown:volume_mounted",
                true,
            ),
            (
                "volume unmounted",
                m(|s| s.volume_mounted = Some(false)),
                "evidence_failed:volume_mounted",
                true,
            ),
            (
                "path absent",
                m(|s| s.path_state = PathState::Absent),
                "evidence_failed:path_present",
                true,
            ),
            (
                "path inaccessible",
                m(|s| s.path_state = PathState::Inaccessible),
                "evidence_unknown:path_present:path_inaccessible",
                true,
            ),
            (
                "path unknown",
                m(|s| s.path_state = PathState::Unknown),
                "evidence_unknown:path_present:path_state_unknown",
                true,
            ),
            (
                "inspection unknown",
                m(|s| s.evidence.inspection_complete = None),
                "evidence_unknown:inspection_complete",
                true,
            ),
            (
                "inspection incomplete",
                m(|s| s.evidence.inspection_complete = Some(false)),
                "evidence_failed:inspection_complete",
                true,
            ),
            (
                "ownership unknown",
                m(|s| s.evidence.ownership_confirmed = None),
                "evidence_unknown:ownership_confirmed",
                true,
            ),
            (
                "ownership unconfirmed",
                m(|s| s.evidence.ownership_confirmed = Some(false)),
                "evidence_failed:ownership_confirmed",
                false,
            ),
            (
                "protected descendant",
                m(|s| s.evidence.protected_descendant = Some(true)),
                "protected:no_protected_descendant",
                false,
            ),
            (
                "protected unknown",
                m(|s| s.evidence.protected_descendant = None),
                "evidence_unknown:no_protected_descendant",
                true,
            ),
            (
                "source repo",
                m(|s| s.evidence.source_repository = Some(true)),
                "protected:no_source_repository",
                false,
            ),
            (
                "source repo unknown",
                m(|s| s.evidence.source_repository = None),
                "evidence_unknown:no_source_repository",
                true,
            ),
            (
                "user data",
                m(|s| s.evidence.user_data = Some(true)),
                "protected:no_user_data",
                false,
            ),
            (
                "user data unknown",
                m(|s| s.evidence.user_data = None),
                "evidence_unknown:no_user_data",
                true,
            ),
            (
                "placeholder",
                m(|s| s.evidence.cloud_placeholder = Some(true)),
                "protected:no_cloud_placeholder",
                false,
            ),
            (
                "placeholder unknown",
                m(|s| s.evidence.cloud_placeholder = None),
                "evidence_unknown:no_cloud_placeholder",
                true,
            ),
            (
                "age below",
                m(|s| s.age_days = Some(0)),
                "age_below_threshold:",
                false,
            ),
            (
                "age unknown",
                m(|s| s.age_days = None),
                "evidence_unknown:age_threshold_met",
                true,
            ),
            (
                "volume id unknown",
                m(|s| s.volume_id = None),
                "evidence_unknown:volume_id",
                true,
            ),
            (
                "volume id blank",
                m(|s| s.volume_id = Some("  ".into())),
                "evidence_unknown:volume_id",
                true,
            ),
        ];
        for id in actionable_ids() {
            for (label, mutate, reason, unknown) in &table {
                let mut scan = clean(&id);
                mutate(&mut scan);
                let f = eval(&id, &scan).unwrap_or_else(|| panic!("{id}/{label}: no finding"));
                assert!(!f.eligible, "{id}/{label}");
                assert!(has(&f, reason), "{id}/{label}: {:?}", f.reasons);
                assert_eq!(
                    !f.unknown_signals.is_empty(),
                    *unknown,
                    "{id}/{label}: {:?}",
                    f.unknown_signals
                );
            }
        }
    }

    #[test]
    fn unknown_liveness_never_hides_in_use_and_has_a_cause() {
        for id in actionable_ids() {
            // In use is preserved even when other evidence is missing.
            let mut scan = clean(&id);
            scan.liveness = Liveness::InUse;
            scan.evidence.inspection_complete = None;
            let f = eval(&id, &scan).unwrap();
            assert_eq!(f.liveness, Liveness::InUse, "{id}");
            assert!(!f.eligible);

            for (label, mutate, cause) in [
                (
                    "unmounted",
                    m(|s| s.volume_mounted = Some(false)),
                    "volume_not_mounted",
                ),
                (
                    "incomplete",
                    m(|s| s.evidence.inspection_complete = Some(false)),
                    "inspection_incomplete_or_unknown",
                ),
                (
                    "inaccessible",
                    m(|s| s.path_state = PathState::Inaccessible),
                    "path_inaccessible",
                ),
                (
                    "absent",
                    m(|s| s.path_state = PathState::Absent),
                    "path_absent",
                ),
            ] {
                let mut scan = clean(&id);
                mutate(&mut scan);
                let f = eval(&id, &scan).unwrap();
                assert_eq!(f.liveness, Liveness::Unknown, "{id}/{label}");
                assert!(!f.eligible);
                assert!(
                    f.reasons.iter().any(|r| r.contains(cause)),
                    "{id}/{label}: {:?}",
                    f.reasons
                );
            }
        }
    }

    #[test]
    fn contradictory_evidence_is_never_eligible() {
        // Scanner says not in use but a process signal says otherwise.
        for (id, signal, reason) in [
            (
                "chrome-signing-copies",
                "chrome_family_stopped",
                "not_in_use_but_chrome_family_running",
            ),
            (
                "orphan-build-workspaces",
                "owner_lease_inactive",
                "not_in_use_but_owner_lease_active",
            ),
            (
                "stale-build-temp",
                "active_residents_stopped",
                "not_in_use_but_active_residents",
            ),
            (
                "stale-graph-index",
                "generator_stopped",
                "not_in_use_but_generating_tool_running",
            ),
            (
                "obsolete-app-backups",
                "app_process_stopped",
                "not_in_use_but_app_process_running",
            ),
            (
                "xcode-artifacts",
                "simulator_not_in_use",
                "not_in_use_but_simulator_in_use",
            ),
        ] {
            let mut scan = clean(id);
            assert_eq!(scan.liveness, Liveness::NotInUse);
            set_signal(&mut scan, signal, Some(false));
            let f = eval(id, &scan).unwrap();
            assert!(!f.eligible, "{id}");
            assert!(
                has(&f, &format!("evidence_conflict:{reason}")),
                "{id}: {:?}",
                f.reasons
            );
        }

        // Replacement newer but the app is recorded as not installed.
        let mut scan = clean("obsolete-app-backups");
        scan.evidence.app_installed = Some(false);
        let f = eval("obsolete-app-backups", &scan).unwrap();
        assert!(!f.eligible);
        assert!(has(
            &f,
            "evidence_conflict:replacement_newer_but_app_not_installed"
        ));

        // Startup and external at once.
        let mut scan = clean("stale-graph-index");
        scan.is_startup_volume = Some(true);
        scan.is_external_volume = Some(true);
        let f = eval("stale-graph-index", &scan).unwrap();
        assert!(!f.eligible);
        assert!(has(&f, "evidence_conflict:volume_startup_and_external"));
    }

    #[test]
    fn volume_scope_must_be_confirmed_not_assumed() {
        for id in actionable_ids() {
            let r = rule(&id);
            for scope in &r.volumes {
                let (flag_unknown, flag_false): (Mutator, Mutator) = match scope {
                    VolumeScope::ExternalVolume => (
                        m(|s| s.is_external_volume = None),
                        m(|s| s.is_external_volume = Some(false)),
                    ),
                    VolumeScope::StartupVolume => (
                        m(|s| s.is_startup_volume = None),
                        m(|s| s.is_startup_volume = Some(false)),
                    ),
                    VolumeScope::AnyMountedLocal => continue,
                };
                let mut scan = clean(&id);
                flag_unknown(&mut scan);
                let f = eval(&id, &scan).unwrap();
                assert!(!f.eligible, "{id}");
                assert!(
                    has(&f, "evidence_unknown:volume_scope"),
                    "{id}: {:?}",
                    f.reasons
                );
                assert!(f.unknown_signals.contains(&"volume_scope".to_string()));

                // Known to be on another kind of volume: out of scope entirely.
                let mut scan = clean(&id);
                flag_false(&mut scan);
                assert!(eval(&id, &scan).is_none(), "{id}");
            }
        }
    }

    #[test]
    fn missing_measured_size_is_reported_not_invented() {
        for id in actionable_ids() {
            let r = rule(&id);
            let (name, clear): (&str, Mutator) = match r.measurement {
                Measurement::CloneAwareUniqueBytes => {
                    ("unique_bytes", m(|s| s.unique_bytes = None))
                }
                Measurement::AttributedAllocation => {
                    ("attributed_bytes", m(|s| s.attributed_bytes = None))
                }
                Measurement::LogicalBytes => ("logical_bytes", m(|s| s.logical_bytes = None)),
                Measurement::ExplanationOnly => panic!("{id}"),
            };
            let mut scan = clean(&id);
            clear(&mut scan);
            let f = eval(&id, &scan).unwrap();
            assert!(!f.eligible, "{id}");
            assert!(
                has(&f, &format!("size_unknown:{name}")),
                "{id}: {:?}",
                f.reasons
            );
            assert!(f.unknown_signals.contains(&name.to_string()));

            // Sizes pass through untouched; estimates are never derived.
            let mut scan = clean(&id);
            scan.logical_bytes = None;
            scan.attributed_bytes = None;
            scan.unique_bytes = None;
            let f = eval(&id, &scan).unwrap();
            assert_eq!(f.logical_bytes, None);
            assert_eq!(f.attributed_bytes, None);
            assert_eq!(f.unique_bytes, None);
            assert_eq!(f.deletion_estimate_lower, None);
            assert_eq!(f.deletion_estimate_upper, None);
        }

        // A zero size is a known size.
        let mut scan = clean("workspace-trash");
        scan.attributed_bytes = Some(0);
        assert!(eval("workspace-trash", &scan).unwrap().eligible);

        // Inverted bounds are withheld and flagged.
        let mut scan = clean("workspace-trash");
        scan.deletion_estimate_lower = Some(10);
        scan.deletion_estimate_upper = Some(1);
        let f = eval("workspace-trash", &scan).unwrap();
        assert!(!f.eligible);
        assert_eq!(
            (f.deletion_estimate_lower, f.deletion_estimate_upper),
            (None, None)
        );
        assert!(has(&f, "estimate_inconsistent"));

        // Valid bounds are passed through as supplied.
        let mut scan = clean("workspace-trash");
        scan.deletion_estimate_lower = Some(1);
        scan.deletion_estimate_upper = Some(10);
        let f = eval("workspace-trash", &scan).unwrap();
        assert!(f.eligible);
        assert_eq!(
            (f.deletion_estimate_lower, f.deletion_estimate_upper),
            (Some(1), Some(10))
        );
    }

    #[test]
    fn report_only_findings_name_every_unknown_signal() {
        let mut scan = clean("orphan-build-workspaces");
        scan.evidence.owner_state_complete = None;
        scan.evidence.owner_lease_active = None;
        scan.evidence.user_data = None;
        scan.age_days = None;
        scan.attributed_bytes = None;
        let f = eval("orphan-build-workspaces", &scan).unwrap();
        assert!(!f.eligible);
        assert_eq!(
            f.unknown_signals,
            vec![
                "age_threshold_met",
                "attributed_bytes",
                "no_user_data",
                "owner_lease_inactive",
                "owner_state_complete",
            ]
        );
        for name in &f.unknown_signals {
            assert!(
                f.reasons.iter().any(|r| r.contains(name.as_str())),
                "{name} not explained in {:?}",
                f.reasons
            );
        }
        // Unknown evidence is listed even when an earlier failure already
        // makes the row ineligible.
        let mut scan = clean("app-leftovers");
        scan.evidence.app_installed = Some(true);
        scan.evidence.inventory_complete = None;
        let f = eval("app-leftovers", &scan).unwrap();
        assert!(has(&f, "evidence_failed:app_not_installed"));
        assert!(has(&f, "evidence_unknown:inventory_complete"));
    }

    #[test]
    fn path_matching_is_segment_exact_and_case_insensitive() {
        // (rule, path, should produce a finding)
        let table = [
            ("workspace-trash", "/Volumes/Ext/.workspace-trash/a", true),
            ("workspace-trash", "/Volumes/Ext/.WORKSPACE-TRASH/A", true),
            (
                "workspace-trash",
                "\\Volumes\\Ext\\.workspace-trash\\a",
                true,
            ),
            (
                "workspace-trash",
                "/Volumes/Ext//.workspace-trash/./a/",
                true,
            ),
            ("workspace-trash", "/Volumes/Ext/.workspace-trash", false),
            ("workspace-trash", "/Volumes/Ext/.workspace-trash/", false),
            (
                "workspace-trash",
                "/Volumes/Ext/.workspace-trash-old/a",
                false,
            ),
            ("workspace-trash", "/Volumes/Ext/x.workspace-trash/a", false),
            ("workspace-trash", "/Volumes/.workspace-trash/a", false),
            (
                "workspace-trash",
                "/Volumes/Ext/Sub/.workspace-trash/a",
                false,
            ),
            (
                "obsolete-app-backups",
                "/Applications/Tool.app.prev-1",
                true,
            ),
            ("obsolete-app-backups", "/Applications/Tool.app.pre-2", true),
            (
                "obsolete-app-backups",
                "/applications/tool.app.PREV-1",
                true,
            ),
            ("obsolete-app-backups", "/Applications/Tool.app", false),
            (
                "obsolete-app-backups",
                "/Applications/Tool.app.prev-1/Contents",
                false,
            ),
            (
                "obsolete-app-backups",
                "/Applications/Sub/Tool.app.prev-1",
                false,
            ),
            (
                "obsolete-app-backups",
                "/Applications2/Tool.app.prev-1",
                false,
            ),
            ("app-leftovers", "/Users/u/Library/Caches/com.example", true),
            ("app-leftovers", "/Users/u/Library/Caches", false),
            ("app-leftovers", "/Users/u/Library/Caches-old/x", false),
            (
                "app-leftovers",
                "/Users/u/Library/Application Support/Foo",
                true,
            ),
            (
                "app-leftovers",
                "/Users/u/Library/Application Support",
                false,
            ),
            ("app-leftovers", "/Library/Preferences/x.plist", true),
            ("app-leftovers", "/Library/Preferences", false),
            ("stale-graph-index", "/Volumes/Ext/p/q/graph-1.json", true),
            (
                "stale-graph-index",
                "/Volumes/Ext/p/q/graph.json.bak",
                false,
            ),
            ("stale-graph-index", "/Volumes/Ext/p/q/index9.db", true),
            ("stale-graph-index", "/Volumes/Ext/p/.index", false),
            ("stale-build-temp", "/Volumes/Ext/.build-home/tmpabc", true),
            (
                "stale-build-temp",
                "/Volumes/Ext/.build-home/a/b/runs/1",
                true,
            ),
            ("stale-build-temp", "/Volumes/Ext/.build-home/runs", false),
            (
                "stale-build-temp",
                "/Volumes/Ext/.build-home/tmpabc/deeper",
                false,
            ),
            (
                "chrome-signing-copies",
                "/var/folders/a/b/com.google.Chrome.code_sign_clone/code_sign_clone.9",
                true,
            ),
            (
                "chrome-signing-copies",
                "/var/folders/a/b/com.google.Chrome.code_sign_clone",
                false,
            ),
            (
                "chrome-signing-copies",
                "/var/folders/a/b/com.example.code_sign_clone/code_sign_clone.9",
                false,
            ),
            (
                "xcode-artifacts",
                "/Users/u/Library/Developer/CoreSimulator/Devices/ABC",
                true,
            ),
            (
                "xcode-artifacts",
                "/Users/u/Library/Developer/CoreSimulator/Devices",
                false,
            ),
            (
                "xcode-artifacts",
                "/Library/Developer/CoreSimulator/Profiles/Runtimes/iOS.simruntime",
                true,
            ),
            (
                "agent-temp-model-cache",
                "/Volumes/Ext/u/tmp/local-assistants-1/x",
                true,
            ),
            (
                "agent-temp-model-cache",
                "/Volumes/Ext/u/tmp/local-assistants-1",
                false,
            ),
            (
                "orphan-build-workspaces",
                "/Volumes/Ext/.rightkit-managed/ws/j",
                true,
            ),
            (
                "orphan-build-workspaces",
                "/Volumes/Ext/.rightkit-managed",
                false,
            ),
        ];
        for (id, path, expect) in table {
            let mut scan = clean(id);
            scan.path = path.to_string();
            assert_eq!(eval(id, &scan).is_some(), expect, "{id} {path}");
        }
    }

    #[test]
    fn relative_and_traversing_paths_match_but_never_become_eligible() {
        for (path, problem) in [
            ("Volumes/Ext/.workspace-trash/a", "relative"),
            (
                "/Volumes/Ext/.workspace-trash/../Documents/x",
                "parent_traversal",
            ),
            (
                "\\Volumes\\Ext\\.workspace-trash\\..\\x",
                "parent_traversal",
            ),
        ] {
            let mut scan = clean("workspace-trash");
            scan.path = path.into();
            let f = eval("workspace-trash", &scan).unwrap_or_else(|| panic!("{path}"));
            assert!(!f.eligible, "{path}");
            assert!(
                has(&f, &format!("path_not_canonical:{problem}")),
                "{path}: {:?}",
                f.reasons
            );
        }
    }

    #[test]
    fn finding_ids_are_stable_and_order_independent() {
        let id = "workspace-trash";
        let a = stable_finding_id(id, "/Volumes/Ext/.workspace-trash/a");
        assert_eq!(a, stable_finding_id(id, "/Volumes/Ext/.workspace-trash/a"));
        assert_eq!(
            a,
            stable_finding_id(id, "\\Volumes\\Ext\\.workspace-trash\\a")
        );
        assert_eq!(
            a,
            stable_finding_id(id, "/Volumes//Ext/./.workspace-trash/a/")
        );
        assert_ne!(a, stable_finding_id(id, "/Volumes/Ext/.workspace-trash/b"));
        assert_ne!(a, stable_finding_id(id, "/Volumes/Ext/.Workspace-Trash/a"));
        assert_ne!(a, stable_finding_id(id, "Volumes/Ext/.workspace-trash/a"));
        assert_ne!(
            a,
            stable_finding_id("other", "/Volumes/Ext/.workspace-trash/a")
        );
        assert!(a.starts_with("finding:workspace-trash:"));

        let rules = pack().rules;
        let mut rows: Vec<ScanMetadata> = actionable_ids().iter().map(|i| clean(i)).collect();
        let forward = evaluate_all(&rules, &rows);
        rows.reverse();
        let reversed = evaluate_all(&rules, &rows);
        let ids = |v: &[Finding]| v.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&forward), ids(&reversed));
        let mut sorted = ids(&forward);
        sorted.sort();
        assert_eq!(ids(&forward), sorted);
        assert_eq!(
            serde_json::to_string(&forward).unwrap(),
            serde_json::to_string(&reversed).unwrap()
        );
        // Rule order does not change the output either.
        let mut shuffled = rules.clone();
        shuffled.reverse();
        assert_eq!(ids(&forward), ids(&evaluate_all(&shuffled, &rows)));
    }

    #[test]
    fn duplicate_rows_collapse_and_conflicts_are_ineligible() {
        let rules = pack().rules;
        let good = clean("workspace-trash");
        let same = evaluate_all(&rules, &[good.clone(), good.clone()]);
        assert_eq!(same.len(), 1);
        assert!(same[0].eligible);

        // Same path, one row eligible and one with unknown liveness.
        let mut bad = good.clone();
        bad.evidence.inspection_complete = None;
        for rows in [[good.clone(), bad.clone()], [bad.clone(), good.clone()]] {
            let out = evaluate_all(&rules, &rows);
            assert_eq!(out.len(), 1);
            assert!(!out[0].eligible);
            assert!(has(&out[0], "evidence_conflict:duplicate_scan_rows"));
        }

        // Same path, both eligible but with different sizes: still withheld.
        let mut other = good.clone();
        other.attributed_bytes = Some(999);
        let out = evaluate_all(&rules, &[good, other]);
        assert_eq!(out.len(), 1);
        assert!(!out[0].eligible);
    }

    #[test]
    fn explicit_unknown_defaults_are_never_eligible() {
        // A bare row (everything unknown) must not become eligible for any rule.
        let rules = pack().rules;
        for id in actionable_ids() {
            let scan = ScanMetadata {
                path: sample_path(&id).into(),
                ..Default::default()
            };
            let f = rules
                .iter()
                .find(|r| r.id == id)
                .unwrap()
                .evaluate(&scan)
                .unwrap();
            assert!(!f.eligible, "{id}");
            assert_eq!(f.liveness, Liveness::Unknown);
            assert!(!f.unknown_signals.is_empty());
            assert!(!f.reasons.is_empty());
        }
    }

    #[test]
    fn findings_carry_rule_text_for_the_report() {
        let f = eval("workspace-trash", &clean("workspace-trash")).unwrap();
        assert_eq!(f.risk, Risk::Review);
        assert_eq!(f.route, CleanupRoute::Trash);
        assert!(
            f.route_detail
                .as_deref()
                .is_some_and(|t| t.contains("explicit review"))
        );
        assert_eq!(f.rule_version, rule("workspace-trash").rule_version);
    }
}
