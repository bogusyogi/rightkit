//! Single-instance arbitration with its outcomes decided: a second process exits, and a claim that
//! could not be made is an error the host reports. [`claim_for_app`] also delivers the links a second
//! launch carries.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::deep_link::{self, Route};
use crate::instance;
use crate::url_queue::OpenedUrlQueue;

/// The held claim. Keep it for the process lifetime and [`release`](Self::release) it at exit.
pub struct InstanceGuard(Mutex<Option<instance::Arbitration>>);

impl InstanceGuard {
    pub fn release(&self) {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
    }
}

/// Claim `app_id`; a later launch calls `on_second` with its argument vector. Exits the process with
/// code 0 when another instance holds the claim.
///
/// # Errors
///
/// The claim is unavailable or `app_id` is invalid; the string is the reason.
pub fn claim(
    app_id: &str,
    version: &str,
    on_second: impl Fn(Vec<String>) + Send + Sync + 'static,
) -> Result<InstanceGuard, String> {
    let on_second = Arc::new(move |launch: instance::SecondInstance| on_second(launch.argv));
    match instance::arbitrate(app_id, version, on_second) {
        instance::Arbitration::Primary(hosted) => Ok(InstanceGuard(Mutex::new(Some(
            instance::Arbitration::Primary(hosted),
        )))),
        instance::Arbitration::Secondary => std::process::exit(0),
        instance::Arbitration::Unavailable(reason) => Err(reason),
        instance::Arbitration::InvalidAppId(invalid) => Err(invalid.to_string()),
    }
}

/// How an app receives links of its own scheme: from its launch arguments, from the system and from a
/// second launch. Kept in a `static`.
pub struct OpenedLinks {
    pub scheme: &'static str,
    pub routes: &'static [Route],
    /// The event that hands the page the accepted URLs.
    pub event: &'static str,
    /// Keeps the URLs for a page that does not listen yet.
    pub queue: Mutex<OpenedUrlQueue>,
}

impl OpenedLinks {
    /// Queue the links among `raw` whose route is accepted and emit them. Anything else in `raw`, such
    /// as another argument, is skipped.
    pub fn opened(&self, app: &AppHandle<Wry>, raw: impl IntoIterator<Item = String>) {
        let urls = self.accept(raw);
        if !urls.is_empty() {
            if let Err(error) = app.emit(self.event, urls) {
                eprintln!("[desktop] emit failed and was ignored: {error:?}");
            }
        }
    }

    /// Take the queued URLs, oldest first.
    pub fn take(&self) -> Vec<String> {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain_at(Instant::now())
    }

    fn accept(&self, raw: impl IntoIterator<Item = String>) -> Vec<String> {
        let schemes = [self.scheme.to_owned()];
        let links: Vec<String> = raw
            .into_iter()
            .filter_map(|raw| deep_link::parse(&raw, &schemes))
            .map(|link| link.raw)
            .collect();
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_routed(links, self.scheme, self.routes)
    }
}

/// [`claim`] `app_id` for `app` and manage the guard. A later launch hands its links to `links`, then
/// `focus` runs on the main thread. Release the guard at exit with [`release`].
///
/// # Errors
///
/// As [`claim`]; the app must not start.
pub fn claim_for_app(
    app: &AppHandle<Wry>,
    app_id: &str,
    links: &'static OpenedLinks,
    focus: fn(&AppHandle<Wry>),
) -> Result<(), String> {
    let handle = app.clone();
    let version = app.package_info().version.to_string();
    let guard = claim(app_id, &version, move |argv| {
        links.opened(&handle, argv.into_iter().skip(1));
        let focused = handle.clone();
        if let Err(error) = handle.run_on_main_thread(move || focus(&focused)) {
            eprintln!("[desktop] run_on_main_thread failed and was ignored: {error:?}");
        }
    })?;
    app.manage(guard);
    Ok(())
}

/// Release the guard [`claim_for_app`] manages, if there is one.
pub fn release(app: &AppHandle<Wry>) {
    if let Some(guard) = app.try_state::<InstanceGuard>() {
        guard.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_routed_links_of_the_scheme_are_queued() {
        let links = OpenedLinks {
            scheme: "demo",
            routes: &[Route {
                kind: "recipes",
                id: deep_link::is_slug,
                id_rule: "is not a valid slug",
            }],
            event: "opened",
            queue: Mutex::new(OpenedUrlQueue::new(4, Duration::from_secs(60))),
        };
        let accepted = links.accept(
            [
                "--flag",
                "other://recipes/tea",
                "demo://unknown/tea",
                "demo://recipes/tea",
            ]
            .map(String::from),
        );
        assert_eq!(accepted, ["demo://recipes/tea"]);
        assert_eq!(links.take(), accepted);
        assert!(links.take().is_empty());
    }
}
