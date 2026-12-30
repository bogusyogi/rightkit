use super::*;

pub(super) fn spawn_event_forwarder(sh: &Arc<Shared>, client: &Arc<EngineClient>) {
    let rx = client.subscribe();
    let shared = Arc::clone(sh);
    let _ = thread::Builder::new()
        .name(format!("{}-events", sh.cfg.name))
        .spawn(move || {
            for frame in rx {
                shared
                    .event_subs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|tx| tx.send(frame.clone()).is_ok());
            }
        });
}

/// Watches one generation until its connection ends, pinging if configured,
/// then reaps the process and hands the result to the restart policy.
pub(super) fn monitor(
    sh: Arc<Shared>,
    generation: u64,
    client: Arc<EngineClient>,
    mut tail: StderrTail,
) {
    let health = sh.cfg.health.clone();
    let mut tracker = health.as_ref().map(|h| {
        let startup = h.interval * (h.unhealthy_threshold + 2) + h.timeout;
        HealthTracker::new(
            HealthPolicy::new(
                startup.max(Duration::from_millis(1)),
                h.unhealthy_threshold.max(1),
            )
            .expect("non-zero health policy"),
            Duration::ZERO,
        )
    });
    let t0 = Instant::now();
    let mut next_probe = t0 + health.as_ref().map(|h| h.interval).unwrap_or_default();
    let mut killed = None;
    loop {
        let wait = match &health {
            Some(_) => next_probe
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(5)),
            None => Duration::from_millis(200),
        };
        if client.wait_closed(wait) {
            break;
        }
        let (Some(h), Some(tr)) = (&health, tracker.as_mut()) else {
            continue;
        };
        if Instant::now() < next_probe {
            continue;
        }
        next_probe = Instant::now() + h.interval;
        let probe = match client.call_timeout(&h.method, json!({}), None, h.timeout) {
            Ok(_) => HealthProbe::Success,
            Err(e) if e.code == "engine_exited" => break,
            Err(_) => HealthProbe::Failure,
        };
        if matches!(
            tr.observe(t0.elapsed(), probe),
            HealthOutcome::Unhealthy { .. } | HealthOutcome::StartupTimedOut
        ) {
            *sh.wedge.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((generation, ExitReason::HealthKill));
            killed = client.kill(sh.cfg.shutdown_grace);
            break;
        }
    }
    let status = killed.or_else(|| client.reap(sh.cfg.shutdown_grace));
    let code = status.and_then(|s| s.code());
    let text = tail.finish_within(Duration::from_millis(500));
    let reason = {
        let mut w = sh.wedge.lock().unwrap_or_else(|e| e.into_inner());
        match w.take() {
            Some((g, r)) if g == generation => r,
            other if client.write_stalled() => {
                *w = other;
                ExitReason::RpcTimeoutKill
            }
            other => {
                *w = other;
                if code.is_some() {
                    ExitReason::Exited
                } else {
                    ExitReason::Eof
                }
            }
        }
    };
    on_end(&sh, generation, reason, code, text);
}

pub(super) fn kill_wedged(
    sh: &Arc<Shared>,
    generation: u64,
    client: &Arc<EngineClient>,
    reason: ExitReason,
) {
    *sh.wedge.lock().unwrap_or_else(|e| e.into_inner()) = Some((generation, reason));
    client.kill(sh.cfg.shutdown_grace);
}

/// A generation ended (or failed to boot). Stale generations are ignored; an
/// intentional shutdown never restarts; otherwise the restart policy decides.
pub(super) fn on_end(
    sh: &Arc<Shared>,
    generation: u64,
    reason: ExitReason,
    code: Option<i32>,
    stderr: String,
) {
    let mut g = sh.lock();
    if g.generation != generation {
        return;
    }
    g.client = None;
    g.last_exit = Some(LastExit {
        code,
        reason: reason.to_string(),
        stderr,
    });
    if g.shutting_down {
        g.lifecycle = Lifecycle::Down;
        g.terminal = Some(Terminal::Stopped);
        drop(g);
        sh.cv.notify_all();
        return;
    }
    let Some(token) = g.token.take() else { return };
    let now = sh.now();
    let exit_msg = match code {
        Some(c) => format!("engine exited ({reason}, code {c})"),
        None => format!("engine ended ({reason})"),
    };
    let restarts_before = g.restarts;
    let outcome = g.tracker.exited(token, now);
    let decision = match &outcome {
        RestartOutcome::Restart(_) => "restarting",
        RestartOutcome::AwaitingDemand => "restart on next call",
        RestartOutcome::Exhausted => "restart budget exhausted",
        RestartOutcome::Stopped | RestartOutcome::IgnoredStale => "restart disabled",
    };
    let observed = sh
        .cfg
        .exit_observer
        .clone()
        .map(|o| (o, format!("{exit_msg}; {decision}")));
    match outcome {
        RestartOutcome::Restart(permit) => {
            g.lifecycle = Lifecycle::Recovering;
            g.terminal = None;
            g.restarts = g.restarts.saturating_add(1);
            g.recovery_from.get_or_insert_with(Instant::now);
            sh.emit(
                &g,
                format!("{exit_msg}; restarting in {:?}", permit.delay()),
                None,
            );
            drop(g);
            schedule_restart(sh, permit);
        }
        RestartOutcome::AwaitingDemand => {
            g.lifecycle = Lifecycle::Down;
            g.terminal = None;
            g.on_demand_pending = true;
            sh.emit(
                &g,
                format!("{exit_msg}; will restart on the next call"),
                None,
            );
            drop(g);
        }
        RestartOutcome::Exhausted => {
            g.lifecycle = Lifecycle::Down;
            let n = g.tracker.restarts_in_window(now);
            let text = format!("{exit_msg}; restart budget exhausted ({n} restarts in the window)");
            g.terminal = Some(Terminal::Failed {
                reason: text.clone(),
            });
            sh.emit(&g, text, None);
            drop(g);
        }
        RestartOutcome::Stopped | RestartOutcome::IgnoredStale => {
            g.lifecycle = Lifecycle::Down;
            let text = format!("{exit_msg}; restart disabled");
            g.terminal = Some(Terminal::Failed {
                reason: text.clone(),
            });
            sh.emit(&g, text, None);
            drop(g);
        }
    }
    if let Some((observer, text)) = observed {
        observer.engine_exited(&sh.cfg.name, &text, restarts_before);
    }
    sh.cv.notify_all();
}

/// Wait out the backoff, then boot the replacement if the permit is still valid.
pub(super) fn schedule_restart(sh: &Arc<Shared>, permit: RestartPermit) {
    let shared = Arc::clone(sh);
    let delay = permit.delay();
    // Start after the exit was timed: passing this deadline also passes permit.not_before.
    let deadline = Instant::now().checked_add(delay);
    let _ = thread::Builder::new()
        .name(format!("{}-restart", sh.cfg.name))
        .spawn(move || {
            match deadline {
                Some(deadline) => sleep_until(deadline, Instant::now, thread::sleep),
                None => thread::sleep(delay),
            }
            {
                let g = shared.lock();
                if g.shutting_down
                    || g.lifecycle != Lifecycle::Recovering
                    || !g.tracker.permit_valid(&permit, shared.now())
                {
                    return;
                }
            }
            let _ = boot(&shared, false);
        });
}

/// Recheck the monotonic clock after every wake. An early wake must not silently discard a
/// not-yet-valid restart permit and leave the supervisor Recovering without scheduled work.
pub(super) fn sleep_until(
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    mut sleep: impl FnMut(Duration),
) {
    loop {
        let left = deadline.saturating_duration_since(now());
        if left.is_zero() {
            return;
        }
        sleep(left);
    }
}
