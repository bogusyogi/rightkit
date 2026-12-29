//! Check scheduler: change-type rules, coalescing, single-flight admission and stale-result discard.

use std::collections::{BTreeMap, VecDeque};

use crate::sensor_key::SensorTier;

pub const COALESCE_WINDOW_MS: u64 = 150;
pub const COALESCE_MAX_HOLD_MS: u64 = 1500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeType {
    BodyEdit,
    SurfaceChange,
    ConfigChange,
    DependencyChange,
    TestOnly,
    FormatOnly,
    Stop,
    Request,
    Milestone,
    Gate,
}

pub fn tiers_for(change: ChangeType) -> Vec<SensorTier> {
    use SensorTier::{FastLocal, Full, LiveSemantic, Syntax, Targeted};
    match change {
        ChangeType::FormatOnly => vec![Syntax, FastLocal],
        ChangeType::BodyEdit | ChangeType::TestOnly => vec![Syntax, FastLocal, LiveSemantic],
        ChangeType::SurfaceChange | ChangeType::ConfigChange | ChangeType::DependencyChange => {
            vec![Syntax, FastLocal, LiveSemantic]
        }
        ChangeType::Stop | ChangeType::Request | ChangeType::Milestone => vec![Targeted],
        ChangeType::Gate => vec![Full],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeWidth {
    EditedFile,
    FileAndCallers,
    ReverseDependents,
    WholePackage,
}

pub fn scope_for(change: ChangeType, tier: SensorTier) -> ScopeWidth {
    match (change, tier) {
        (ChangeType::ConfigChange | ChangeType::DependencyChange, _) => ScopeWidth::WholePackage,
        (ChangeType::SurfaceChange, SensorTier::Syntax) => ScopeWidth::FileAndCallers,
        (ChangeType::SurfaceChange, SensorTier::LiveSemantic) => ScopeWidth::ReverseDependents,
        (_, SensorTier::Targeted | SensorTier::Full) => ScopeWidth::WholePackage,
        _ => ScopeWidth::EditedFile,
    }
}

#[derive(Debug, Default)]
pub struct Coalescer {
    pending: BTreeMap<String, (u64, u64)>,
}

impl Coalescer {
    pub fn push(&mut self, file: impl Into<String>, at_ms: u64) {
        self.pending
            .entry(file.into())
            .and_modify(|(_, last)| *last = at_ms)
            .or_insert((at_ms, at_ms));
    }

    pub fn drain_ready(&mut self, now_ms: u64) -> Vec<String> {
        let ready: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, (first, last))| {
                now_ms.saturating_sub(*last) >= COALESCE_WINDOW_MS
                    || now_ms.saturating_sub(*first) >= COALESCE_MAX_HOLD_MS
            })
            .map(|(file, _)| file.clone())
            .collect();
        for file in &ready {
            self.pending.remove(file);
        }
        ready
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRequest {
    pub scope: String,
    pub tier: SensorTier,
    pub input_digest: String,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Run,
    Joined,
    Queued,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionVerdict {
    Accepted { waiters: usize },
    DiscardedStale { waiters: usize },
    Unknown,
}

type FlightKey = (SensorTier, String);

#[derive(Debug)]
struct Flight {
    scope: String,
    waiters: usize,
}

#[derive(Debug)]
pub struct Scheduler {
    max_running_per_tier: BTreeMap<SensorTier, usize>,
    current_version: BTreeMap<String, u64>,
    running: BTreeMap<FlightKey, Flight>,
    queued: VecDeque<CheckRequest>,
    stale_scopes: BTreeMap<String, u64>,
}

impl Default for Scheduler {
    fn default() -> Self {
        let mut limits = BTreeMap::new();
        limits.insert(SensorTier::Syntax, 4);
        limits.insert(SensorTier::FastLocal, 2);
        limits.insert(SensorTier::LiveSemantic, 1);
        limits.insert(SensorTier::Targeted, 1);
        limits.insert(SensorTier::Full, 1);
        Self {
            max_running_per_tier: limits,
            current_version: BTreeMap::new(),
            running: BTreeMap::new(),
            queued: VecDeque::new(),
            stale_scopes: BTreeMap::new(),
        }
    }
}

impl Scheduler {
    pub fn note_version(&mut self, scope: &str, version: u64) {
        let slot = self.current_version.entry(scope.to_string()).or_insert(0);
        if version > *slot {
            *slot = version;
        }
    }

    pub fn is_stale(&self, scope: &str) -> bool {
        self.stale_scopes.contains_key(scope)
    }

    fn running_in_tier(&self, tier: SensorTier) -> usize {
        self.running.keys().filter(|(t, _)| *t == tier).count()
    }

    pub fn submit(&mut self, request: CheckRequest) -> Admission {
        self.note_version(&request.scope, request.version);
        let key = (request.tier, request.input_digest.clone());
        if let Some(flight) = self.running.get_mut(&key) {
            flight.waiters += 1;
            return Admission::Joined;
        }
        if self
            .queued
            .iter()
            .any(|q| q.tier == request.tier && q.input_digest == request.input_digest)
        {
            return Admission::Joined;
        }
        let limit = self
            .max_running_per_tier
            .get(&request.tier)
            .copied()
            .unwrap_or(1);
        if self.running_in_tier(request.tier) >= limit {
            self.queued.push_back(request);
            return Admission::Queued;
        }
        self.running.insert(
            key,
            Flight {
                scope: request.scope,
                waiters: 1,
            },
        );
        Admission::Run
    }

    pub fn complete(
        &mut self,
        tier: SensorTier,
        input_digest: &str,
        ran_version: u64,
    ) -> CompletionVerdict {
        let Some(flight) = self.running.remove(&(tier, input_digest.to_string())) else {
            return CompletionVerdict::Unknown;
        };
        let current = self
            .current_version
            .get(&flight.scope)
            .copied()
            .unwrap_or(ran_version);
        if ran_version < current {
            self.stale_scopes.insert(flight.scope, current);
            CompletionVerdict::DiscardedStale {
                waiters: flight.waiters,
            }
        } else {
            self.stale_scopes.remove(&flight.scope);
            CompletionVerdict::Accepted {
                waiters: flight.waiters,
            }
        }
    }

    pub fn next_runnable(&mut self) -> Option<CheckRequest> {
        let position = self.queued.iter().position(|request| {
            let limit = self
                .max_running_per_tier
                .get(&request.tier)
                .copied()
                .unwrap_or(1);
            self.running_in_tier(request.tier) < limit
        })?;
        let request = self.queued.remove(position)?;
        self.running.insert(
            (request.tier, request.input_digest.clone()),
            Flight {
                scope: request.scope.clone(),
                waiters: 1,
            },
        );
        Some(request)
    }

    pub fn running_count(&self) -> usize {
        self.running.len()
    }

    pub fn queued_count(&self) -> usize {
        self.queued.len()
    }
}
