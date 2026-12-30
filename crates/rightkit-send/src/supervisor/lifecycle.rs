use super::*;

impl<H: ShareHost> Supervisor<H> {
    fn expand_home(&self, path: &str) -> PathBuf {
        match path.strip_prefix("~/") {
            Some(rest) => self.host.home().join(rest),
            None if path == "~" => self.host.home(),
            None => PathBuf::from(path),
        }
    }

    fn downloads_dir(&self) -> PathBuf {
        #[cfg(windows)]
        {
            if let Some(path) = rightkit_fs::app_dirs::user_dirs::downloads() {
                return path;
            }
        }
        self.host.home().join("Downloads")
    }

    /// The wanted service configuration; `None` while sharing is switched off.
    fn wanted(&self) -> Option<Config> {
        let settings = self.host.settings();
        let keys = self.host.setting_keys();
        if settings[keys.enabled].as_bool() == Some(false) {
            return None;
        }
        let alias = settings[keys.alias]
            .as_str()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_string)
            .unwrap_or_else(crate::host_info::computer_name);
        let folder = self.folder_in(&settings);
        Some(self.host.config(alias, folder))
    }

    /// Where received files go.
    pub fn save_dir(&self) -> PathBuf {
        self.folder_in(&self.host.settings())
    }

    fn folder_in(&self, settings: &Value) -> PathBuf {
        settings[self.host.setting_keys().save_folder]
            .as_str()
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(|folder| self.expand_home(folder))
            .unwrap_or_else(|| self.downloads_dir())
    }

    fn held_identity(&self) -> Option<Arc<ZeroizingIdentity>> {
        self.identity.lock().ok()?.clone()
    }

    pub fn provide_identity(&self, frame_hex: &str) -> Result<(), String> {
        let bundle = handoff::bundle_from_hex(frame_hex)
            .map_err(|e| self.host.text(Text::HandOverRefused(&e)))?;
        let identity = handoff::identity_from_bundle(&bundle, &self.host.identity_entries())
            .map_err(|failure| self.host.text(Text::HandOverUnfit(failure)))?;
        let changed = {
            let mut held = self
                .identity
                .lock()
                .map_err(|_| self.host.text(Text::IdentityLocked))?;
            if held
                .as_ref()
                .is_some_and(|h| h.fingerprint() == identity.fingerprint())
            {
                return Ok(());
            }
            held.replace(Arc::new(identity)).is_some()
        };
        if changed {
            self.stop();
        }
        self.identity_fired.store(true, Ordering::SeqCst);
        self.wake.notify();
        Ok(())
    }

    fn same(a: &Config, b: &Config) -> bool {
        a.alias == b.alias && a.port == b.port && a.trust_path == b.trust_path
    }

    fn start_service(&'static self, config: Config) -> Result<Service, String> {
        let identity = self
            .held_identity()
            .ok_or_else(|| self.host.text(Text::WaitingForIdentity))?;
        Service::start_secret_checked(
            config,
            &identity,
            Arc::new(move |event| self.on_event(event)),
            Arc::new(move |fingerprint: &str| self.host.lan_standing(fingerprint)),
        )
        .map_err(|e| self.host.error_words(&e))
    }

    pub(super) fn reconcile(&'static self) {
        let want = self.wanted();
        let running = self.running.lock().ok().and_then(|r| r.clone());
        match (want, running) {
            (None, None) => {}
            (None, Some(_)) => {
                self.stop();
            }
            (Some(want), Some(running)) if Self::same(&want, &running) => {
                if let Some(service) = self.current_service() {
                    service.set_save_dir(want.save_dir.clone());
                }
                if let Ok(mut r) = self.running.lock() {
                    *r = Some(want);
                }
                self.changed();
            }
            (Some(want), previous) => {
                if previous.is_some() {
                    self.stop();
                    rightkit_wait::named("share reconcile pause")
                        .settle(Duration::from_millis(300));
                }
                let mut result = self.start_service(want.clone());
                for _ in 0..3 {
                    if result.is_ok()
                        || matches!(&result, Err(m) if *m == self.host.text(Text::WaitingForIdentity))
                    {
                        break;
                    }
                    rightkit_wait::named("share reconcile pause")
                        .settle(Duration::from_millis(250));
                    result = self.start_service(want.clone());
                }
                match result {
                    Ok(service) => {
                        if let Ok(mut s) = self.service.lock() {
                            *s = Some(Arc::new(service));
                        }
                        if let Ok(mut r) = self.running.lock() {
                            *r = Some(want);
                        }
                        if let Ok(mut e) = self.error.lock() {
                            *e = None;
                        }
                    }
                    Err(message) => {
                        if let Ok(mut e) = self.error.lock() {
                            *e = Some(message);
                        }
                    }
                }
                self.changed();
            }
        }
    }

    fn stop(&self) {
        let old = self.service.lock().ok().and_then(|mut s| s.take());
        if let Some(service) = old {
            service.stop();
        }
        if let Ok(mut r) = self.running.lock() {
            *r = None;
        }
        self.changed();
    }
}
