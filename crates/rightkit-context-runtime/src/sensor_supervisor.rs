use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use rightkit_repo_graph::sensor_key::SensorKey;
use rightkit_sandbox::{Reservation, ResourceAuthority, ResourceKind, SandboxedChild};

pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
pub const CRASH_WINDOW: Duration = Duration::from_secs(600);
pub const CRASH_LIMIT: usize = 5;
pub const BACKOFF_BASE: Duration = Duration::from_secs(2);
pub const BACKOFF_MAX: Duration = Duration::from_secs(120);
pub const TERMINATE_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub idle_timeout: Duration,
    pub machine_memory_budget_bytes: u64,
    pub crash_window: Duration,
    pub crash_limit: usize,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
}

impl SupervisorConfig {
    pub fn new(machine_memory_budget_bytes: u64) -> Self {
        Self {
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            machine_memory_budget_bytes,
            crash_window: CRASH_WINDOW,
            crash_limit: CRASH_LIMIT,
            backoff_base: BACKOFF_BASE,
            backoff_max: BACKOFF_MAX,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Ready,
    Backoff { until: Instant },
    Stopped,
    Disabled,
}

struct Record {
    phase: Phase,
    child: Option<SandboxedChild>,
    reservation: Option<Reservation>,
    memory_bytes: u64,
    last_used: Instant,
    active_requests: u32,
    crashes: Vec<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferReason {
    Backoff,
    MemoryBudget,
    ProcessSlots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartDecision {
    AlreadyRunning,
    Start,
    Deferred(DeferReason),
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    NotStarted,
    Pending,
    Ready,
    Unknown,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorEvent {
    Crashed {
        key: SensorKey,
        restart_not_before: Instant,
    },
    Disabled {
        key: SensorKey,
    },
    IdleStopped {
        key: SensorKey,
    },
    Evicted {
        key: SensorKey,
    },
}

pub struct SensorSupervisor {
    config: SupervisorConfig,
    authority: ResourceAuthority,
    records: BTreeMap<SensorKey, Record>,
    rustright_memory_bytes: u64,
}

impl SensorSupervisor {
    pub fn new(config: SupervisorConfig, authority: ResourceAuthority) -> Self {
        Self {
            config,
            authority,
            records: BTreeMap::new(),
            rustright_memory_bytes: 0,
        }
    }

    pub fn authority(&self) -> &ResourceAuthority {
        &self.authority
    }

    pub fn set_rustright_memory(&mut self, bytes: u64) {
        self.rustright_memory_bytes = bytes;
    }

    pub fn memory_in_use(&self) -> u64 {
        self.records
            .values()
            .filter(|record| record.child.is_some() || record.phase == Phase::Starting)
            .map(|record| record.memory_bytes)
            .sum()
    }

    pub fn running_count(&self) -> usize {
        self.records
            .values()
            .filter(|record| record.child.is_some())
            .count()
    }

    fn available(&self) -> u64 {
        self.config
            .machine_memory_budget_bytes
            .saturating_sub(self.rustright_memory_bytes)
            .saturating_sub(self.memory_in_use())
    }

    fn stop_record(record: &mut Record) {
        if let Some(mut child) = record.child.take() {
            let reaped = matches!(
                child.terminate_tree_bounded(TERMINATE_GRACE),
                Ok(rightkit_child_process::ReapOutcome::Exited(_))
            );
            if !reaped {
                record.child = Some(child);
                return;
            }
        }
        record.reservation = None;
    }

    fn evict_for(&mut self, needed: u64, requester: &SensorKey, events: &mut Vec<SupervisorEvent>) {
        let mut candidates: Vec<(Instant, SensorKey)> = self
            .records
            .iter()
            .filter(|(key, record)| {
                *key != requester
                    && record.child.is_some()
                    && record.active_requests == 0
                    && matches!(record.phase, Phase::Ready | Phase::Starting)
            })
            .map(|(key, record)| (record.last_used, key.clone()))
            .collect();
        candidates.sort();
        for (_, key) in candidates {
            if self.available() >= needed {
                break;
            }
            if let Some(record) = self.records.get_mut(&key) {
                Self::stop_record(record);
                if record.child.is_none() {
                    record.phase = Phase::Stopped;
                    events.push(SupervisorEvent::Evicted { key });
                }
            }
        }
    }

    pub fn request(
        &mut self,
        key: &SensorKey,
        estimated_memory_bytes: u64,
        now: Instant,
    ) -> (StartDecision, Vec<SupervisorEvent>) {
        let mut events = Vec::new();
        if let Some(record) = self.records.get_mut(key) {
            record.last_used = now;
            match record.phase {
                Phase::Disabled => return (StartDecision::Disabled, events),
                Phase::Starting | Phase::Ready => return (StartDecision::AlreadyRunning, events),
                Phase::Backoff { until } if until > now => {
                    return (StartDecision::Deferred(DeferReason::Backoff), events);
                }
                Phase::Backoff { .. } | Phase::Stopped => {}
            }
        }
        if self.available() < estimated_memory_bytes {
            self.evict_for(estimated_memory_bytes, key, &mut events);
        }
        if self.available() < estimated_memory_bytes {
            return (StartDecision::Deferred(DeferReason::MemoryBudget), events);
        }
        let reservation = match self.authority.reserve(ResourceKind::BackgroundProcess) {
            Ok(reservation) => reservation,
            Err(_) => return (StartDecision::Deferred(DeferReason::ProcessSlots), events),
        };
        let record = self.records.entry(key.clone()).or_insert_with(|| Record {
            phase: Phase::Stopped,
            child: None,
            reservation: None,
            memory_bytes: 0,
            last_used: now,
            active_requests: 0,
            crashes: Vec::new(),
        });
        record.phase = Phase::Starting;
        record.reservation = Some(reservation);
        record.memory_bytes = estimated_memory_bytes;
        record.last_used = now;
        (StartDecision::Start, events)
    }

    pub fn attach(
        &mut self,
        key: &SensorKey,
        child: SandboxedChild,
    ) -> Result<(), Box<SandboxedChild>> {
        match self.records.get_mut(key) {
            Some(record) if record.phase == Phase::Starting && record.child.is_none() => {
                record.child = Some(child);
                Ok(())
            }
            _ => Err(Box::new(child)),
        }
    }

    pub fn launch_failed(&mut self, key: &SensorKey, now: Instant) -> Vec<SupervisorEvent> {
        let mut events = Vec::new();
        if let Some(record) = self.records.get_mut(key) {
            record.reservation = None;
            Self::register_crash(&self.config, key, record, now, &mut events);
        }
        events
    }

    pub fn mark_ready(&mut self, key: &SensorKey) {
        if let Some(record) = self.records.get_mut(key) {
            if record.phase == Phase::Starting && record.child.is_some() {
                record.phase = Phase::Ready;
            }
        }
    }

    pub fn readiness(&self, key: &SensorKey) -> Readiness {
        match self.records.get(key).map(|record| record.phase) {
            None | Some(Phase::Stopped) => Readiness::NotStarted,
            Some(Phase::Starting) => Readiness::Pending,
            Some(Phase::Ready) => Readiness::Ready,
            Some(Phase::Backoff { .. }) => Readiness::Unknown,
            Some(Phase::Disabled) => Readiness::Disabled,
        }
    }

    pub fn begin_use(&mut self, key: &SensorKey, now: Instant) -> bool {
        match self.records.get_mut(key) {
            Some(record) if record.phase == Phase::Ready => {
                record.active_requests += 1;
                record.last_used = now;
                true
            }
            _ => false,
        }
    }

    pub fn end_use(&mut self, key: &SensorKey, now: Instant) {
        if let Some(record) = self.records.get_mut(key) {
            record.active_requests = record.active_requests.saturating_sub(1);
            record.last_used = now;
        }
    }

    fn register_crash(
        config: &SupervisorConfig,
        key: &SensorKey,
        record: &mut Record,
        now: Instant,
        events: &mut Vec<SupervisorEvent>,
    ) {
        record.child = None;
        record.reservation = None;
        record.active_requests = 0;
        record.crashes.push(now);
        let window = config.crash_window;
        record
            .crashes
            .retain(|at| now.saturating_duration_since(*at) <= window);
        if record.crashes.len() >= config.crash_limit {
            record.phase = Phase::Disabled;
            events.push(SupervisorEvent::Disabled { key: key.clone() });
            return;
        }
        let exponent = record.crashes.len().saturating_sub(1).min(16) as u32;
        let delay = config
            .backoff_base
            .saturating_mul(1u32 << exponent)
            .min(config.backoff_max);
        let until = now + delay;
        record.phase = Phase::Backoff { until };
        events.push(SupervisorEvent::Crashed {
            key: key.clone(),
            restart_not_before: until,
        });
    }

    pub fn tick(&mut self, now: Instant) -> Vec<SupervisorEvent> {
        let mut events = Vec::new();
        let config = self.config.clone();
        for (key, record) in self.records.iter_mut() {
            let exited = match record.child.as_mut() {
                Some(child) => !matches!(child.try_wait(), Ok(None)),
                None => false,
            };
            if exited {
                Self::register_crash(&config, key, record, now, &mut events);
                continue;
            }
            let idle = record.phase == Phase::Ready
                && record.active_requests == 0
                && now.saturating_duration_since(record.last_used) >= config.idle_timeout;
            if idle {
                Self::stop_record(record);
                if record.child.is_none() {
                    record.phase = Phase::Stopped;
                    events.push(SupervisorEvent::IdleStopped { key: key.clone() });
                }
            }
        }
        events
    }

    pub fn shutdown_all(&mut self) -> usize {
        let mut remaining = 0;
        for record in self.records.values_mut() {
            Self::stop_record(record);
            if record.child.is_some() {
                remaining += 1;
            } else {
                record.phase = Phase::Stopped;
            }
        }
        remaining
    }
}
