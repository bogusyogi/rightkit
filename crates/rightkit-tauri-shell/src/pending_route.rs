//! The route a window's page has not asked for yet: a section requested before the page is ready waits
//! here until the page takes it. One per window, kept in managed state.

use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Default)]
pub struct PendingRoute(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    ready: bool,
    pending: Option<String>,
}

impl PendingRoute {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new window: its page is not ready, and `route` is what it opens on.
    pub fn created(&self, route: Option<String>) {
        let mut inner = self.lock();
        inner.ready = false;
        inner.pending = route;
    }

    /// Kept only while the page is not ready; a ready page is told by the caller's event.
    pub fn requested(&self, route: String) {
        let mut inner = self.lock();
        if !inner.ready {
            inner.pending = Some(route);
        }
    }

    /// The page is ready: take the route that was waiting.
    pub fn ready(&self) -> Option<String> {
        let mut inner = self.lock();
        inner.ready = true;
        inner.pending.take()
    }

    pub fn gone(&self) {
        let mut inner = self.lock();
        inner.ready = false;
        inner.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_waits_until_the_page_is_ready() {
        let route = PendingRoute::default();
        route.created(Some("first".into()));
        route.requested("second".into());
        assert_eq!(route.ready().as_deref(), Some("second"));
        route.requested("late".into());
        assert_eq!(route.ready(), None);
        route.gone();
        route.requested("again".into());
        assert_eq!(route.ready().as_deref(), Some("again"));
    }
}
