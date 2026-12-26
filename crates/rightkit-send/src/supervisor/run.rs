use super::*;

/// How the loop learns that the settings changed.
pub enum SettingsSignal {
    /// A named signal says so; without a listener it is assumed every five seconds.
    Notified(&'static str),
    /// The host's own check, run every two seconds.
    Polled(fn() -> bool),
    None,
}

impl<H: ShareHost> Supervisor<H> {
    pub(super) fn post(&self, name: &str) {
        if let Err(error) = rightkit_signal::post(name) {
            self.mesh()
                .host
                .failed("signal.post_failed", error.to_string());
        }
    }

    fn listen(&'static self, settings: &SettingsSignal) -> bool {
        let names = self.host.notifications();
        let mut watched = vec![names.command, names.control];
        if let SettingsSignal::Notified(name) = settings {
            watched.push(*name);
        }
        match rightkit_signal::Watcher::start(&watched, move |index, _name| match index {
            0 => {
                self.commands_fired.store(true, Ordering::SeqCst);
                self.wake.notify();
            }
            1 => self.host.control_requested(),
            _ => {
                self.settings_fired.store(true, Ordering::SeqCst);
                self.wake.notify();
            }
        }) {
            Ok(watcher) => {
                *self
                    .watcher
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(watcher);
                true
            }
            Err(_) => false,
        }
    }

    /// The loop. It never returns: the host runs it on its own thread. `each_wake` runs on every
    /// pass.
    pub fn run(&'static self, settings: SettingsSignal, mut each_wake: impl FnMut()) {
        let begun = Instant::now();
        let listening = self.listen(&settings);
        self.listening.store(listening, Ordering::SeqCst);
        self.commands_fired.store(true, Ordering::SeqCst);
        let watched = begun.elapsed().as_millis();
        if let SettingsSignal::Polled(check) = &settings {
            let _ = check();
        }
        let mut settings_checked = Instant::now();
        let mut last_write = Instant::now() - Duration::from_secs(10);
        let mut last_reconcile = Instant::now() - Duration::from_secs(60);
        let mut last_drain = Instant::now();
        self.host.chat_load();
        let loaded = begun.elapsed().as_millis();
        self.host.chat_sync();
        self.host.line(&format!(
            "chat start: commands watched {watched} ms, policy loaded {loaded} ms, synced {} ms",
            begun.elapsed().as_millis()
        ));
        self.host.chat_start();
        self.reconcile();
        let mut last_chat_sync = Instant::now() - Duration::from_secs(10);
        let drain_every = if listening {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(1)
        };
        loop {
            // safety net, the Chat sync, a failing service's retry, a polled settings check.
            let mut next = (last_drain + drain_every)
                .min(last_chat_sync + Duration::from_secs(2))
                .min(last_write + Duration::from_secs(5));
            if self.dirty.load(Ordering::Relaxed) {
                next = next.min(last_write + Duration::from_millis(120));
            }
            if self.error.lock().ok().is_some_and(|e| e.is_some()) {
                next = next.min(last_reconcile + Duration::from_secs(10));
            }
            match &settings {
                SettingsSignal::Polled(_) => {
                    next = next.min(settings_checked + Duration::from_secs(2));
                }
                SettingsSignal::Notified(_) if !listening => {
                    next = next.min(settings_checked + Duration::from_secs(5));
                }
                _ => {}
            }
            self.wake
                .wait(next.saturating_duration_since(Instant::now()));
            each_wake();
            if self.commands_fired.swap(false, Ordering::SeqCst)
                || last_drain.elapsed() >= drain_every
            {
                last_drain = Instant::now();
                self.drain_commands();
            }
            let failing = self.error.lock().ok().is_some_and(|e| e.is_some());
            let settings_changed = match &settings {
                SettingsSignal::Notified(_) => {
                    self.settings_fired.swap(false, Ordering::SeqCst)
                        || (!listening && settings_checked.elapsed() >= Duration::from_secs(5) && {
                            settings_checked = Instant::now();
                            true
                        })
                }
                SettingsSignal::Polled(check) => {
                    settings_checked.elapsed() >= Duration::from_secs(2) && {
                        settings_checked = Instant::now();
                        check()
                    }
                }
                SettingsSignal::None => false,
            };
            let identity_arrived = self.identity_fired.swap(false, Ordering::SeqCst);
            if settings_changed {
                self.host.settings_changed();
            }
            if settings_changed
                || identity_arrived
                || (failing && last_reconcile.elapsed() >= Duration::from_secs(10))
            {
                last_reconcile = Instant::now();
                self.reconcile();
            }
            if last_chat_sync.elapsed() >= Duration::from_secs(2) {
                last_chat_sync = Instant::now();
                self.host.chat_sync();
            }
            let due = self.dirty.load(Ordering::Relaxed)
                && last_write.elapsed() >= Duration::from_millis(120);
            if due || last_write.elapsed() >= Duration::from_secs(5) {
                self.dirty.store(false, Ordering::Relaxed);
                last_write = Instant::now();
                self.write_state();
            }
        }
    }
}
