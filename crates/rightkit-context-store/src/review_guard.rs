//! Guards on what a background review may change: owner-stated and standing records are protected,
//! a breaker refuses a run that touches too much, and a new route runs dry until acknowledged.

use crate::background_review::BackgroundReviewProposalAdmission;
use rightkit_context_protocol::{
    BackgroundReviewJobKindV1, BackgroundReviewJobV1, BackgroundReviewReasonV1,
};
use rightkit_memory_core::review::{
    MemoryCandidateV1, SemanticCurationKindV1, SemanticCurationProposalV1,
};
use rightkit_memory_store::SessionEvent as StoreSessionEvent;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const NOTICING_MIN_QUOTE_CHARS: usize = 12;
pub const NOTICING_MAX_QUOTE_CHARS: usize = 400;

const OWNER_EVENT_TYPES: [&str; 4] = [
    "user_message",
    "user_prompt",
    "user_turn",
    "voice_transcript",
];

const OWNER_TEXT_FIELDS: [&str; 3] = ["text", "content", "prompt"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticingRefusal {
    NoQuote,
    QuoteTooShort,
    QuoteTooLong,
    QuoteNotInOwnWords,
}

impl NoticingRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::NoQuote => "noticing_no_quote",
            Self::QuoteTooShort => "noticing_quote_too_short",
            Self::QuoteTooLong => "noticing_quote_too_long",
            Self::QuoteNotInOwnWords => "noticing_quote_not_in_own_words",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticedPreference {
    pub quote: String,
    pub source_event_id: String,
    pub source_seq: u64,
}

pub fn owner_utterances(events: &[StoreSessionEvent]) -> Vec<(&str, u64, &str)> {
    events
        .iter()
        .filter(|event| OWNER_EVENT_TYPES.contains(&event.event_type.as_str()))
        .filter_map(|event| {
            OWNER_TEXT_FIELDS
                .iter()
                .find_map(|field| event.payload.get(*field).and_then(|v| v.as_str()))
                .map(|text| (event.event_id.as_str(), event.seq, text))
        })
        .collect()
}

pub fn admit_preference_notice(
    utterances: &[(&str, u64, &str)],
    quote: &str,
) -> Result<NoticedPreference, NoticingRefusal> {
    if quote.trim().is_empty() {
        return Err(NoticingRefusal::NoQuote);
    }
    let length = quote.chars().count();
    if length < NOTICING_MIN_QUOTE_CHARS {
        return Err(NoticingRefusal::QuoteTooShort);
    }
    if length > NOTICING_MAX_QUOTE_CHARS {
        return Err(NoticingRefusal::QuoteTooLong);
    }
    utterances
        .iter()
        .find(|(_, _, text)| text.contains(quote))
        .map(|(event_id, seq, _)| NoticedPreference {
            quote: quote.to_owned(),
            source_event_id: (*event_id).to_owned(),
            source_seq: *seq,
        })
        .ok_or(NoticingRefusal::QuoteNotInOwnWords)
}

pub fn noticing_may_run(
    foreground_active: bool,
    activity_units: u64,
    job_kind: BackgroundReviewJobKindV1,
) -> bool {
    !foreground_active
        && activity_units > 0
        && job_kind == BackgroundReviewJobKindV1::AdaptBehavioralReview
}

const REVIEW_BREAKER_PERCENT_ENV: &str = "BACKGROUND_REVIEW_BREAKER_PERCENT";
pub const REVIEW_BREAKER_DEFAULT_PERCENT: u64 = 25;
pub const REVIEW_ROUTES_FILE: &str = "background-review-routes.json";
pub const REVIEW_DRY_RUN_FILE: &str = "background-review-dry-run.jsonl";
pub const OWNER_STATED_PRODUCER: &str = "push:owner";
pub const STANDING_DECISION_AUTHORITIES: [&str; 2] = ["A0", "A1"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewGuardRefusal {
    ProtectedTarget {
        proposal_id: String,
        memory_id: String,
    },
    CircuitBreaker {
        touched: usize,
        read: usize,
        percent: u64,
    },
    DryRunOnly {
        route: String,
    },
}

impl ReviewGuardRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ProtectedTarget { .. } => "review_guard_protected_target",
            Self::CircuitBreaker { .. } => "review_guard_circuit_breaker",
            Self::DryRunOnly { .. } => "review_guard_dry_run_only",
        }
    }
}

pub fn review_breaker_percent() -> u64 {
    crate::paths::host_env(REVIEW_BREAKER_PERCENT_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| (1..=100).contains(value))
        .unwrap_or(REVIEW_BREAKER_DEFAULT_PERCENT)
}

fn kind_invalidates_or_merges(kind: SemanticCurationKindV1) -> bool {
    matches!(
        kind,
        SemanticCurationKindV1::Contradiction
            | SemanticCurationKindV1::Supersession
            | SemanticCurationKindV1::StaleSemanticAssumption
            | SemanticCurationKindV1::Merge
            | SemanticCurationKindV1::NearDuplicate
    )
}

pub fn withhold_protected(
    proposals: &[SemanticCurationProposalV1],
    protected: &std::collections::BTreeSet<String>,
) -> (Vec<SemanticCurationProposalV1>, Vec<ReviewGuardRefusal>) {
    let mut kept = Vec::with_capacity(proposals.len());
    let mut withheld = Vec::new();
    for proposal in proposals {
        match proposal
            .target_memory_ids
            .iter()
            .find(|id| protected.contains(id.as_str()))
        {
            Some(memory_id) => withheld.push(ReviewGuardRefusal::ProtectedTarget {
                proposal_id: proposal.proposal_id.clone(),
                memory_id: memory_id.clone(),
            }),
            None => kept.push(proposal.clone()),
        }
    }
    (kept, withheld)
}

pub fn check_circuit_breaker(
    proposals: &[SemanticCurationProposalV1],
    read: usize,
    percent: u64,
) -> Result<(), ReviewGuardRefusal> {
    let touched: std::collections::BTreeSet<&str> = proposals
        .iter()
        .filter(|proposal| kind_invalidates_or_merges(proposal.kind))
        .flat_map(|proposal| proposal.target_memory_ids.iter().map(String::as_str))
        .collect();
    check_touched_breaker(touched.len(), read, percent)
}

pub fn check_touched_breaker(
    touched: usize,
    read: usize,
    percent: u64,
) -> Result<(), ReviewGuardRefusal> {
    if (touched as u64).saturating_mul(100) > (read as u64).saturating_mul(percent) {
        return Err(ReviewGuardRefusal::CircuitBreaker {
            touched,
            read,
            percent,
        });
    }
    Ok(())
}

pub const CURATE_ROUTE: &str = "memory-curate@dream-1";
pub const CURATE_PROPOSALS_FILE: &str = "memory-curate-proposals.jsonl";

#[derive(Clone, Debug)]
pub struct CurateGuard {
    pub protected: std::collections::BTreeSet<String>,
    pub percent: u64,
    pub ledger: ReviewRouteLedger,
}

impl CurateGuard {
    pub fn for_database(db: &Path, protected: std::collections::BTreeSet<String>) -> Self {
        Self {
            protected,
            percent: review_breaker_percent(),
            ledger: ReviewRouteLedger::new(&db.with_file_name(CURATE_PROPOSALS_FILE)),
        }
    }

    pub fn record_dry_run(&self, lines: &[String]) -> Result<(), String> {
        self.ledger.record_dry_run(CURATE_ROUTE)?;
        if lines.is_empty() {
            return Ok(());
        }
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.ledger.dry_run_path())
            .map_err(|error| error.to_string())?;
        for line in lines {
            writeln!(file, "{line}").map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct ReviewRoutes {
    #[serde(default)]
    dry_run: std::collections::BTreeSet<String>,
    #[serde(default)]
    cleared: std::collections::BTreeSet<String>,
}

#[derive(Clone, Debug)]
pub struct ReviewRouteLedger {
    path: PathBuf,
}

impl ReviewRouteLedger {
    pub fn new(proposals_path: &Path) -> Self {
        Self {
            path: proposals_path.with_file_name(REVIEW_ROUTES_FILE),
        }
    }

    pub fn dry_run_path(&self) -> PathBuf {
        self.path.with_file_name(REVIEW_DRY_RUN_FILE)
    }

    fn load(&self) -> ReviewRoutes {
        fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn store(&self, routes: &ReviewRoutes) -> Result<(), String> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| "review route ledger has no parent folder".to_owned())?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let bytes = serde_json::to_vec(routes).map_err(|error| error.to_string())?;
        rightkit_fs::atomic_write(&self.path, &bytes).map_err(|error| error.to_string())
    }

    pub fn is_cleared(&self, route: &str) -> bool {
        self.load().cleared.contains(route)
    }

    pub fn record_dry_run(&self, route: &str) -> Result<(), String> {
        let mut routes = self.load();
        if routes.cleared.contains(route) || !routes.dry_run.insert(route.to_owned()) {
            return Ok(());
        }
        self.store(&routes)
    }

    pub fn acknowledge(&self, route: &str) -> Result<bool, String> {
        let mut routes = self.load();
        if !routes.dry_run.remove(route) {
            return Ok(false);
        }
        routes.cleared.insert(route.to_owned());
        self.store(&routes)?;
        Ok(true)
    }
}

pub fn review_route_id(provider: &str, prompt_version: &str) -> String {
    format!("{provider}@{prompt_version}")
}

pub struct GuardedProposalAdmission<'a> {
    inner: &'a dyn BackgroundReviewProposalAdmission,
    protected: std::collections::BTreeSet<String>,
    read: usize,
    percent: u64,
    route: String,
    ledger: ReviewRouteLedger,
    refusals: std::sync::Mutex<Vec<ReviewGuardRefusal>>,
}

impl<'a> GuardedProposalAdmission<'a> {
    pub fn new(
        inner: &'a dyn BackgroundReviewProposalAdmission,
        protected: std::collections::BTreeSet<String>,
        read: usize,
        percent: u64,
        route: String,
        ledger: ReviewRouteLedger,
    ) -> Self {
        Self {
            inner,
            protected,
            read,
            percent,
            route,
            ledger,
            refusals: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn refusals(&self) -> Vec<ReviewGuardRefusal> {
        self.refusals
            .lock()
            .map(|refusals| refusals.clone())
            .unwrap_or_default()
    }

    fn refuse(&self, refusal: ReviewGuardRefusal) {
        if let Ok(mut refusals) = self.refusals.lock() {
            refusals.push(refusal);
        }
    }

    fn dry_run(&self, lines: &[String]) -> Result<(), BackgroundReviewReasonV1> {
        self.ledger
            .record_dry_run(&self.route)
            .map_err(|_| BackgroundReviewReasonV1::ProposalSinkUnavailable)?;
        if !lines.is_empty() {
            use std::io::Write;
            let path = self.ledger.dry_run_path();
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|_| BackgroundReviewReasonV1::ProposalSinkUnavailable)?;
            for line in lines {
                writeln!(file, "{line}")
                    .map_err(|_| BackgroundReviewReasonV1::ProposalSinkUnavailable)?;
            }
        }
        self.refuse(ReviewGuardRefusal::DryRunOnly {
            route: self.route.clone(),
        });
        Ok(())
    }
}

impl BackgroundReviewProposalAdmission for GuardedProposalAdmission<'_> {
    fn admit_curation(
        &self,
        job: &BackgroundReviewJobV1,
        proposals: &[SemanticCurationProposalV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        if !self.ledger.is_cleared(&self.route) {
            let lines: Vec<String> = proposals
                .iter()
                .filter_map(|proposal| {
                    serde_json::to_string(&serde_json::json!({
                        "route": self.route,
                        "kind": "semantic_curation",
                        "proposal": proposal,
                    }))
                    .ok()
                })
                .collect();
            return self.dry_run(&lines);
        }
        let (kept, withheld) = withhold_protected(proposals, &self.protected);
        for refusal in withheld {
            self.refuse(refusal);
        }
        if let Err(refusal) = check_circuit_breaker(&kept, self.read, self.percent) {
            self.refuse(refusal);
            return Err(BackgroundReviewReasonV1::InvalidProposal);
        }
        if kept.is_empty() {
            return Ok(());
        }
        self.inner.admit_curation(job, &kept)
    }

    fn admit_memory_candidates(
        &self,
        job: &BackgroundReviewJobV1,
        candidates: &[MemoryCandidateV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        if !self.ledger.is_cleared(&self.route) {
            return self.dry_run(&[]);
        }
        self.inner.admit_memory_candidates(job, candidates)
    }

    fn admit_adapt_proposals(
        &self,
        job: &BackgroundReviewJobV1,
        proposals: &[rightkit_adapt::learner::AdaptLearnerProposalV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        if !self.ledger.is_cleared(&self.route) {
            return self.dry_run(&[]);
        }
        self.inner.admit_adapt_proposals(job, proposals)
    }
}

pub fn protected_memory_ids(
    db: &crate::MemDb,
) -> Result<(std::collections::BTreeSet<String>, usize), String> {
    let conn = db.lock();
    let mut statement = conn
        .prepare(
            "SELECT id FROM memories WHERE lifecycle_state = 'active'
             AND (producer = ?1 OR authority IN (?2, ?3))",
        )
        .map_err(|error| format!("protected memories: {error}"))?;
    let rows = statement
        .query_map(
            rightkit_db::rusqlite::params![
                OWNER_STATED_PRODUCER,
                STANDING_DECISION_AUTHORITIES[0],
                STANDING_DECISION_AUTHORITIES[1]
            ],
            |row| row.get::<_, String>(0),
        )
        .map_err(|error| format!("protected memories: {error}"))?;
    let protected = rows
        .collect::<rightkit_db::rusqlite::Result<std::collections::BTreeSet<String>>>()
        .map_err(|error| format!("protected memories: {error}"))?;
    drop(statement);
    let read: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM memories WHERE lifecycle_state = 'active'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("review read count: {error}"))?;
    Ok((protected, usize::try_from(read).unwrap_or(0)))
}
