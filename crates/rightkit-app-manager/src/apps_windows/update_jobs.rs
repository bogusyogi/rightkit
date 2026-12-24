//! The winget update jobs a host runs: the freshness check, the save, the automatic pass, an
//! upgrade verified by the new version, and Undo through the previous installer.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use super::rollback;
use super::updates::{self as winget, AppUpdate, Saved, UpdateReport};
use super::{Installed, now_secs};
use crate::apps::jobs::{UpdateJob, app_stem, run_exclusive};

/// The sentences of the update jobs.
#[derive(Clone, Copy)]
pub struct WingetSentences {
    pub upgrading: &'static str,
    pub restoring: &'static str,
    /// The sentence for a finished upgrade to a version.
    pub updated: fn(&str) -> String,
    /// The sentence for a finished restore of a version.
    pub restored: fn(&str) -> String,
    /// The name an Undo is recorded under.
    pub undo_name: fn(&str) -> String,
}

/// What the jobs ask of the program they run in.
#[derive(Clone, Copy)]
pub struct UpdateHost {
    /// Where previous installers are kept.
    pub installers: fn() -> PathBuf,
    /// The host's name in the new version check.
    pub host_name: &'static str,
    pub installed: fn() -> Vec<Installed>,
    pub load: fn() -> Option<Saved>,
    pub save: fn(&Saved),
    /// The automatic update switch.
    pub auto_enabled: fn() -> bool,
    pub record: fn(&str, bool),
    pub log: fn(&str),
    pub words: WingetSentences,
}

/// What a job sends.
pub enum UpdateEvent<'a> {
    Row(&'a AppUpdate),
    Done(UpdateReport),
    Job(UpdateJob),
}

impl UpdateHost {
    fn report(&self, saved: Option<&Saved>) -> UpdateReport {
        let report = winget::report_of(saved);
        match rollback::with_undo(report.clone(), &(self.installers)()) {
            Ok(with_undo) => with_undo,
            Err(error) => {
                (self.log)(&format!("app update Undo list: {error}"));
                report
            }
        }
    }

    pub fn cached(&self) -> UpdateReport {
        self.report((self.load)().as_ref())
    }

    fn installed_version(&self, path: &str) -> Option<String> {
        (self.installed)()
            .into_iter()
            .find(|app| app.entry.path == path)
            .and_then(|app| app.entry.version.clone())
    }

    fn verify_new_version(
        &self,
        path: &str,
        before: Option<&str>,
        latest: Option<&str>,
    ) -> Result<String, String> {
        winget::verify_new_version(
            &|path| self.installed_version(path),
            self.host_name,
            path,
            before,
            latest,
        )
    }

    fn auto_update(&self, saved: &mut Saved) {
        // `VerifyFn` is `'static`, so the closure owns a copy of the host.
        let host = *self;
        let attempts = winget::auto_update(
            saved,
            (self.auto_enabled)(),
            &(self.installers)(),
            &winget::upgrade,
            &move |path: &str, before: Option<&str>, latest: Option<&str>| {
                host.verify_new_version(path, before, latest)
            },
        );
        for attempt in attempts {
            (self.record)(&app_stem(&attempt.path), attempt.ok);
        }
    }

    /// Sends the saved report while it is fresh, else checks winget, unless a check is running.
    pub fn refresh(
        &self,
        busy: &'static AtomicBool,
        force: bool,
        emit: impl Fn(UpdateEvent<'_>) + Send + 'static,
    ) {
        let host = *self;
        run_exclusive(busy, move || {
            if !force {
                if let Some(saved) = (host.load)() {
                    if winget::is_fresh(&saved, now_secs()) {
                        emit(UpdateEvent::Done(host.report(Some(&saved))));
                        return;
                    }
                }
            }
            let installed = (host.installed)();
            let found = winget::check(&installed, &|row: &AppUpdate| {
                emit(UpdateEvent::Row(row));
            });
            match found {
                Ok(found) => {
                    let mut saved: Saved = found.into();
                    host.auto_update(&mut saved);
                    (host.save)(&saved);
                    emit(UpdateEvent::Done(host.report(Some(&saved))));
                }
                Err(error) => {
                    (host.log)(&format!("winget update check failed: {error}"));
                    emit(UpdateEvent::Done(host.report((host.load)().as_ref())));
                }
            }
        });
    }

    fn undo(
        &self,
        path: String,
        record: rollback::Previous,
        emit: impl Fn(UpdateEvent<'_>) + Send + 'static,
    ) -> String {
        let host = *self;
        let job = move |path: &str, state: &'static str, message: String| {
            emit(UpdateEvent::Job(UpdateJob::new(path, state, message)))
        };
        job(&path, "running", host.words.restoring.into());
        let name = (host.words.undo_name)(&app_stem(&path));
        std::thread::spawn(move || {
            let restored = rollback::restore(&(host.installers)(), record, &|path| {
                host.installed_version(path)
            });
            match restored {
                Ok(version) => {
                    (host.record)(&name, true);
                    job(&path, "done", (host.words.restored)(&version));
                }
                Err(message) => {
                    (host.record)(&name, false);
                    job(&path, "failed", message)
                }
            }
        });
        "running".into()
    }

    /// Upgrades the app at `path`; with no newer version on offer, restores the previous one.
    pub fn update(
        &self,
        path: String,
        emit: impl Fn(UpdateEvent<'_>) + Send + 'static,
    ) -> Result<String, String> {
        let host = *self;
        let saved = (host.load)();
        let target = winget::upgrade_target(saved.as_ref(), &path);
        if target.is_err() {
            if let Some(record) = rollback::undo_target(&(host.installers)(), &path)? {
                return Ok(host.undo(path, record, emit));
            }
        }
        let (id, source, before, latest) = target?;
        let job = move |path: &str, state: &'static str, message: String| {
            emit(UpdateEvent::Job(UpdateJob::new(path, state, message)))
        };
        job(&path, "running", host.words.upgrading.into());
        let name = app_stem(&path);
        std::thread::spawn(move || match winget::upgrade(&id, &source) {
            Ok(()) => match host.verify_new_version(&path, before.as_deref(), latest.as_deref()) {
                Ok(now) => {
                    (host.record)(&name, true);
                    if let Some(mut saved) = (host.load)() {
                        winget::forget_updated(&mut saved, &path);
                        (host.save)(&saved);
                    }
                    job(&path, "done", (host.words.updated)(&now));
                }
                Err(message) => {
                    (host.record)(&name, false);
                    job(&path, "failed", message)
                }
            },
            Err(error) => {
                (host.record)(&name, false);
                job(&path, "failed", error)
            }
        });
        Ok("running".into())
    }
}
