use super::LoadSnapshot;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};

/// Default maximum number of simultaneously active cloud inference streams.
/// One connection may hold half of them, so the host decides how many sessions or
/// sub-agents of one account can stream at once (`host_options::active_stream_limit`).
pub fn default_active_stream_limit() -> u32 {
    crate::host_options::active_stream_limit()
}

#[derive(Clone)]
pub struct InferenceScheduler {
    shared: Arc<Semaphore>,
    interactive_reserved: Arc<Semaphore>,
    background_slots: Arc<Semaphore>,
    reserved_slots: usize,
    limit: usize,
    per_connection_limit: usize,
    queued: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
    buffered_events: Arc<AtomicUsize>,
    per_connection: Arc<Mutex<BTreeMap<String, usize>>>,
    connection_slots: Arc<Mutex<BTreeMap<String, Arc<Semaphore>>>>,
    per_route: Arc<Mutex<BTreeMap<String, usize>>>,
}

/// Admission class for one inference request. Background classes share the
/// bounded pool; interactive work can also consume a reserved slot that
/// background fan-out can never occupy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InferenceLane {
    Interactive,
    Background,
}

/// Cancellation authority for one queued or active inference job.
///
/// A job uses one Tokio watch pair: queued acquisition observes its receiver,
/// while cancellation releases an already active lease immediately.
#[derive(Clone)]
pub struct SchedulerJob {
    cancellation: watch::Sender<bool>,
    active: Arc<Mutex<Option<Arc<ActiveLease>>>>,
}

pub struct SchedulerPermit {
    lease: Arc<ActiveLease>,
    job: SchedulerJob,
}

struct ActiveLease {
    lane_permit: Mutex<Option<OwnedSemaphorePermit>>,
    connection_permit: Mutex<Option<OwnedSemaphorePermit>>,
    background_permit: Mutex<Option<OwnedSemaphorePermit>>,
    scheduler: InferenceScheduler,
    connection: String,
    route: Option<String>,
    released: AtomicBool,
}

struct QueuedGuard(Arc<AtomicUsize>);

impl QueuedGuard {
    fn new(queued: Arc<AtomicUsize>) -> Self {
        queued.fetch_add(1, Ordering::SeqCst);
        Self(queued)
    }
}

impl Drop for QueuedGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Default for InferenceScheduler {
    fn default() -> Self {
        Self::new(default_active_stream_limit())
    }
}

impl InferenceScheduler {
    pub fn new(limit: u32) -> Self {
        let limit = limit.clamp(1, 32) as usize;
        let reserved_slots = usize::from(limit > 1);
        Self {
            shared: Arc::new(Semaphore::new(limit - reserved_slots)),
            interactive_reserved: Arc::new(Semaphore::new(reserved_slots)),
            background_slots: Arc::new(Semaphore::new(((limit - reserved_slots) / 3).max(1))),
            reserved_slots,
            limit,
            per_connection_limit: (limit / 2).max(1),
            queued: Arc::new(AtomicUsize::new(0)),
            active: Arc::new(AtomicUsize::new(0)),
            buffered_events: Arc::new(AtomicUsize::new(0)),
            per_connection: Arc::new(Mutex::new(BTreeMap::new())),
            connection_slots: Arc::new(Mutex::new(BTreeMap::new())),
            per_route: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn new_job(&self) -> SchedulerJob {
        let (cancellation, _) = watch::channel(false);
        SchedulerJob {
            cancellation,
            active: Arc::new(Mutex::new(None)),
        }
    }

    /// Acquires a FIFO global slot for a non-cancellable caller.
    pub async fn acquire(
        &self,
        connection: &str,
        route: Option<&str>,
    ) -> Result<SchedulerPermit, &'static str> {
        self.acquire_job(&self.new_job(), connection, route).await
    }

    /// Acquires a FIFO global slot for `job`, unless its watch cancellation was
    /// requested while it waited. Tokio's fair semaphore preserves arrival order.
    pub async fn acquire_job(
        &self,
        job: &SchedulerJob,
        connection: &str,
        route: Option<&str>,
    ) -> Result<SchedulerPermit, &'static str> {
        self.acquire_lane_job(job, InferenceLane::Interactive, connection, route)
            .await
    }

    pub async fn acquire_lane_job(
        &self,
        job: &SchedulerJob,
        lane: InferenceLane,
        connection: &str,
        route: Option<&str>,
    ) -> Result<SchedulerPermit, &'static str> {
        let mut cancellation = job.cancellation.subscribe();
        if *cancellation.borrow() {
            return Err("scheduler_cancelled");
        }
        let queued = QueuedGuard::new(self.queued.clone());
        let connection_slots = {
            let mut slots = self
                .connection_slots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slots
                .entry(connection.to_owned())
                .or_insert_with(|| Arc::new(Semaphore::new(self.per_connection_limit)))
                .clone()
        };
        let connection_permit = tokio::select! {
            permit = connection_slots.acquire_owned() => permit.map_err(|_| "scheduler_closed")?,
            changed = cancellation.changed() => {
                match changed {
                    Ok(()) if *cancellation.borrow() => return Err("scheduler_cancelled"),
                    Ok(()) => return Err("scheduler_cancelled"),
                    Err(_) => return Err("scheduler_cancelled"),
                }
            }
        };
        let background_permit = if lane == InferenceLane::Background {
            Some(tokio::select! {
                permit = self.background_slots.clone().acquire_owned() => permit.map_err(|_| "scheduler_closed")?,
                _ = cancellation.changed() => return Err("scheduler_cancelled"),
            })
        } else {
            None
        };
        let lane_permit = self.acquire_lane_permit(lane, &mut cancellation).await?;
        drop(queued);
        if *cancellation.borrow() {
            drop(lane_permit);
            drop(connection_permit);
            return Err("scheduler_cancelled");
        }

        self.active.fetch_add(1, Ordering::SeqCst);
        increment(&self.per_connection, connection);
        if let Some(route) = route {
            increment(&self.per_route, route);
        }
        let lease = Arc::new(ActiveLease {
            lane_permit: Mutex::new(Some(lane_permit)),
            connection_permit: Mutex::new(Some(connection_permit)),
            background_permit: Mutex::new(background_permit),
            scheduler: self.clone(),
            connection: connection.into(),
            route: route.map(str::to_owned),
            released: AtomicBool::new(false),
        });
        *job.active.lock().expect("scheduler job lock poisoned") = Some(lease.clone());

        // Close the tiny race between the first cancellation check & install.
        if *cancellation.borrow() {
            lease.release();
            return Err("scheduler_cancelled");
        }
        Ok(SchedulerPermit {
            lease,
            job: job.clone(),
        })
    }

    async fn acquire_lane_permit(
        &self,
        lane: InferenceLane,
        cancellation: &mut watch::Receiver<bool>,
    ) -> Result<OwnedSemaphorePermit, &'static str> {
        if lane == InferenceLane::Interactive {
            if let Ok(permit) = self.shared.clone().try_acquire_owned() {
                return Ok(permit);
            }
            if self.reserved_slots > 0 {
                return tokio::select! {
                    permit = self.interactive_reserved.clone().acquire_owned() => permit.map_err(|_| "scheduler_closed"),
                    permit = self.shared.clone().acquire_owned() => permit.map_err(|_| "scheduler_closed"),
                    _ = cancellation.changed() => Err("scheduler_cancelled"),
                };
            }
        }
        tokio::select! {
            permit = self.shared.clone().acquire_owned() => permit.map_err(|_| "scheduler_closed"),
            _ = cancellation.changed() => Err("scheduler_cancelled"),
        }
    }

    pub async fn snapshot(&self) -> LoadSnapshot {
        LoadSnapshot {
            queued_agents: self.queued.load(Ordering::SeqCst),
            active_agents: self.active.load(Ordering::SeqCst),
            active_limit: self.limit,
            per_connection_active: self
                .per_connection
                .lock()
                .expect("scheduler connection lock poisoned")
                .clone(),
            per_route_active: self
                .per_route
                .lock()
                .expect("scheduler route lock poisoned")
                .clone(),
            buffered_events: self.buffered_events.load(Ordering::SeqCst),
        }
    }
}

impl Drop for SchedulerPermit {
    fn drop(&mut self) {
        self.lease.release();
        let mut active = self.job.active.lock().expect("scheduler job lock poisoned");
        if active
            .as_ref()
            .is_some_and(|lease| Arc::ptr_eq(lease, &self.lease))
        {
            *active = None;
        }
    }
}

impl ActiveLease {
    fn release(&self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        let lane_permit = self
            .lane_permit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if lane_permit.is_none() {
            return;
        }
        let connection_permit = self
            .connection_permit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let background_permit = self
            .background_permit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        self.scheduler.active.fetch_sub(1, Ordering::SeqCst);
        decrement(&self.scheduler.per_connection, &self.connection);
        if let Some(route) = &self.route {
            decrement(&self.scheduler.per_route, route);
        }
        drop(connection_permit);
        drop(background_permit);
        drop(lane_permit);
    }
}

fn increment(map: &Mutex<BTreeMap<String, usize>>, key: &str) {
    *map.lock()
        .expect("scheduler counter lock poisoned")
        .entry(key.into())
        .or_default() += 1;
}

fn decrement(map: &Mutex<BTreeMap<String, usize>>, key: &str) {
    let mut map = map.lock().expect("scheduler counter lock poisoned");
    if let Some(value) = map.get_mut(key) {
        *value -= 1;
        if *value == 0 {
            map.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    async fn wait_for_queued(scheduler: &InferenceScheduler, expected: usize) {
        while scheduler.snapshot().await.queued_agents < expected {
            tokio::task::yield_now().await;
        }
    }

    async fn acquire_lane(
        scheduler: &InferenceScheduler,
        lane: InferenceLane,
        connection: &str,
    ) -> Result<SchedulerPermit, &'static str> {
        let job = scheduler.new_job();
        scheduler
            .acquire_lane_job(&job, lane, connection, None)
            .await
    }

    #[tokio::test]
    async fn defaults_to_four_active_streams() {
        let snapshot = InferenceScheduler::default().snapshot().await;
        assert_eq!(snapshot.active_limit, 4);
    }

    #[tokio::test]
    async fn interactive_lane_keeps_one_slot_reserved_from_background_fanout() {
        // Limit 2: one shared slot and one slot reserved for interactive work.
        let scheduler = InferenceScheduler::new(2);
        let first = acquire_lane(&scheduler, InferenceLane::Interactive, "direct-a")
            .await
            .unwrap();
        let blocked = tokio::spawn({
            let scheduler = scheduler.clone();
            async move { acquire_lane(&scheduler, InferenceLane::Background, "bg").await }
        });
        wait_for_queued(&scheduler, 1).await;
        let interactive = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            acquire_lane(&scheduler, InferenceLane::Interactive, "operator"),
        )
        .await
        .expect("interactive reserve must remain immediately available")
        .unwrap();
        drop(interactive);
        drop(first);
        drop(blocked.await.unwrap().unwrap());
    }

    #[tokio::test]
    async fn per_connection_limit_prevents_one_provider_from_taking_every_slot() {
        let scheduler = InferenceScheduler::new(4);
        let first = scheduler
            .acquire_lane_job(
                &scheduler.new_job(),
                InferenceLane::Interactive,
                "provider-a",
                None,
            )
            .await
            .unwrap();
        let second = scheduler
            .acquire_lane_job(
                &scheduler.new_job(),
                InferenceLane::Interactive,
                "provider-a",
                None,
            )
            .await
            .unwrap();
        let third = tokio::spawn({
            let scheduler = scheduler.clone();
            async move {
                scheduler
                    .acquire_lane_job(
                        &scheduler.new_job(),
                        InferenceLane::Interactive,
                        "provider-a",
                        None,
                    )
                    .await
            }
        });
        wait_for_queued(&scheduler, 1).await;
        let other = scheduler
            .acquire_lane_job(
                &scheduler.new_job(),
                InferenceLane::Interactive,
                "provider-b",
                None,
            )
            .await
            .unwrap();
        drop(first);
        drop(third.await.unwrap().unwrap());
        drop(second);
        drop(other);
    }

    #[tokio::test]
    async fn background_pool_is_capped_without_blocking_interactive_work() {
        let scheduler = InferenceScheduler::new(4);
        let background = acquire_lane(&scheduler, InferenceLane::Background, "background-a")
            .await
            .unwrap();
        let second_background = tokio::spawn({
            let scheduler = scheduler.clone();
            async move { acquire_lane(&scheduler, InferenceLane::Background, "background-b").await }
        });
        wait_for_queued(&scheduler, 1).await;
        let interactive = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            acquire_lane(&scheduler, InferenceLane::Interactive, "operator"),
        )
        .await
        .expect("interactive work must retain shared admission")
        .unwrap();
        drop(background);
        drop(second_background.await.unwrap().unwrap());
        drop(interactive);
    }

    #[tokio::test]
    async fn overflow_acquires_in_fifo_order() {
        let scheduler = InferenceScheduler::new(1);
        let first = scheduler.acquire("direct-a", None).await.unwrap();
        let (order_sender, mut order_receiver) = mpsc::channel(3);
        let mut tasks = Vec::new();
        for number in 1..=3 {
            let task_scheduler = scheduler.clone();
            let sender = order_sender.clone();
            tasks.push(tokio::spawn(async move {
                let permit = task_scheduler.acquire("direct-a", None).await.unwrap();
                sender.send(number).await.unwrap();
                drop(permit);
            }));
            wait_for_queued(&scheduler, number).await;
        }
        drop(order_sender);
        drop(first);
        assert_eq!(order_receiver.recv().await, Some(1));
        assert_eq!(order_receiver.recv().await, Some(2));
        assert_eq!(order_receiver.recv().await, Some(3));
        for task in tasks {
            task.await.unwrap();
        }
    }
}
