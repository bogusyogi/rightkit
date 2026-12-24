//! A click as a user would make it: the target is scrolled into view, has stopped moving and has
//! nothing on top of it. [`Control::click_settled`].

use crate::control::Control;
use crate::util::{err, Result};
use serde_json::Value;
use std::time::{Duration, Instant};

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

impl Control {
    /// Real pointer click at the centre of `selector`, holding `modifiers`. `what` names the target
    /// in errors and notes. Each wait (for the element to stop moving, for an overlay to clear) is
    /// bounded by `timeout`. Nothing is retried: a click the page did not see, or saw on another
    /// element, is reported on stderr and the caller's own wait finds the fault.
    pub fn click_settled(
        &self,
        selector: &str,
        what: &str,
        modifiers: &[&str],
        timeout: Duration,
    ) -> Result<()> {
        let quoted = Value::String(selector.into()).to_string();
        // As a user would, scroll the target into view first: a native click at
        // coordinates outside the window reaches nothing. To the middle, not the nearest
        // edge, where a bar that stays in view can sit on top of it.
        self.eval(&format!(
            "const e = document.querySelector({quoted}); if (e) e.scrollIntoView({{ block: 'center', inline: 'nearest' }}); return true;"
        ))?;
        // A user does not click a moving target: wait until the element has stopped moving
        // (an image above it may still be loading and shifting the layout).
        let locate = || {
            self.center_of(selector)
                .map_err(|e| crate::util::Error(format!("locate {what}: {e}")))
        };
        let settle = Instant::now() + timeout;
        let mut at = locate()?;
        let (x, y) = loop {
            sleep(120);
            let now = locate()?;
            if (now.0 - at.0).abs() < 0.5 && (now.1 - at.1).abs() < 0.5 {
                break now;
            }
            if Instant::now() >= settle {
                return err(format!("{what} never stopped moving (last at {now:?})"));
            }
            at = now;
        };
        // The pointer lands on whatever is topmost there: make sure that is the target.
        // Transient overlays (a toast) clear on their own, as a user would wait for.
        let probe = format!(
            "const e = document.querySelector({quoted}); const h = document.elementFromPoint({x}, {y});
             const own = e && e.closest('label');
             return !e || !h || e.contains(h) || (own && own.contains(h)) ? null : (h.outerHTML || '').slice(0, 200)"
        );
        let end = Instant::now() + timeout;
        loop {
            let hit = self.eval(&probe)?;
            if hit.is_null() {
                break;
            }
            if Instant::now() >= end {
                return err(format!("click {what} at ({x}, {y}) would land on {hit}"));
            }
            sleep(200);
        }
        // The page records pointer events, so a click it never acted on is named in the log
        // with what the pointer did reach.
        let arm = "if (!window.__rkqaClicks) { window.__rkqaClicks = {n: 0, down: '', up: ''}; \
             const d = (e) => (e.target && e.target.outerHTML || '').slice(0, 120); \
             document.addEventListener('mousedown', (e) => { window.__rkqaClicks.down = d(e); }, true); \
             document.addEventListener('mouseup', (e) => { window.__rkqaClicks.up = d(e); }, true); \
             document.addEventListener('click', (e) => { const c = window.__rkqaClicks; c.n += 1; const w = c.want; \
             c.other = !w || w.contains(e.target) ? null : d(e) + ' | down=' + c.down + ' | up=' + c.up; }, true); } \
             window.__rkqaClicks.down = ''; window.__rkqaClicks.up = ''; window.__rkqaClicks.other = null;";
        // The wanted element is noted before the click and compared as the click arrives: a
        // click that replaces the element (a card that re-renders) would otherwise look like a miss.
        let before = self
            .eval(&format!(
                "{arm} window.__rkqaClicks.want = document.querySelector({quoted}); return window.__rkqaClicks.n;"
            ))?
            .as_f64()
            .unwrap_or(0.0);
        self.click_with(x, y, "left", 1, modifiers)
            .map_err(|e| crate::util::Error(format!("click {what}: {e}")))?;
        for _ in 0..10 {
            // A click that navigates or reloads the page takes the recorder with it.
            let now = self.eval("return window.__rkqaClicks ? window.__rkqaClicks.n : -1")?;
            let now = now.as_f64().unwrap_or(-1.0);
            if now < 0.0 {
                return Ok(());
            }
            if now > before {
                // The page saw a click: say so if it was not on the element asked for.
                let other = self.eval("return window.__rkqaClicks.other")?;
                if let Some(other) = other.as_str() {
                    eprintln!("CLICK HIT ANOTHER ELEMENT: wanted {what} at ({x}, {y}), the page clicked {other}");
                }
                return Ok(());
            }
            sleep(50);
        }
        // A disabled control never dispatches a click either, so this is a note, not a failure.
        let trace = self.eval(&format!(
            "const c = window.__rkqaClicks || {{}}; const a = document.activeElement; \
             const h = document.elementFromPoint({x}, {y}); \
             return 'down=' + (c.down || 'none') + ' | up=' + (c.up || 'none') \
               + ' | same=' + (!!c.down && c.down === c.up) \
               + ' | at-point=' + ((h && h.outerHTML) || 'none').slice(0, 120) \
               + ' | focused=' + ((a && a.outerHTML) || 'none').slice(0, 80) \
               + ' | hasFocus=' + document.hasFocus() + ' | visibility=' + document.visibilityState \
               + ' | dpr=' + window.devicePixelRatio \
               + ' | viewport=' + innerWidth + 'x' + innerHeight \
               + ' | animations=' + document.getAnimations().filter((n) => n.playState === 'running').length"
        ))?;
        eprintln!(
            "CLICK NOT REGISTERED: {what} at logical ({x}, {y}): {}",
            trace.as_str().unwrap_or("")
        );
        Ok(())
    }
}
