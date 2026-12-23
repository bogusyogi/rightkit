//! A journey's driver over one app launched with its owner door ([`crate::owner_launch`]): reads, presses, typing,
//! waits, the health and stop checks, and the first-run legal gate. It runs no page script. Every selector and word comes
//! from the caller.
//!
//! Page text is kept out of error messages unless the caller asks for it ([`AppDriver::page_text_in_errors`]), so a wait
//! that fails while a secret is on screen does not print it.

/// Reads, presses, waits, pointer, window-frame and control-layout helpers on a `RunningApp`.
pub mod dom;

use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::a11y::unnamed_controls;
use crate::owner::{Locator, WaitSpec, WaitState, WaitTarget};
use crate::owner_launch::{OwnerLaunch, QuitReport, RunningApp};
use crate::process::Tracker;

/// One journey step: the error is a message a person reads.
pub type Step<T> = Result<T, String>;

/// Names the step in its error.
pub fn must<T, E: std::fmt::Display>(what: &str, result: Result<T, E>) -> Step<T> {
    result.map_err(|e| format!("{what}: {e}"))
}

/// Fails the test with the step's message.
pub fn check(outcome: Step<()>) {
    assert!(outcome.is_ok(), "{}", outcome.err().unwrap_or_default());
}

/// Poll `probe` every 120 ms until it returns `Some`. At the deadline, an error with `what` and the last probe error. A
/// probe that errors is retried. [`crate::live_app::wait_until`] is the panicking form.
pub fn wait_until<T>(
    what: &str,
    timeout: Duration,
    mut probe: impl FnMut() -> Step<Option<T>>,
) -> Step<T> {
    let deadline = Instant::now() + timeout;
    let mut last = String::from("no reading");
    loop {
        match probe() {
            Ok(Some(value)) => return Ok(value),
            Ok(None) => {}
            Err(error) => last = error,
        }
        if Instant::now() > deadline {
            return Err(format!("{what}: timed out after {timeout:?}; last: {last}"));
        }
        crate::util::sleep_ms(120);
    }
}

/// The suite root the installed app uses.
pub fn suite() -> Step<rightkit_roots::Suite> {
    must(
        "the per-user suite root",
        rightkit_roots::Suite::per_user_default(),
    )
}

/// Connects to the door `service` as the client `client`.
pub fn connect_door(service: &str, client: &str) -> Step<rightkit_daemon::Client> {
    rightkit_daemon::Client::connect(&suite()?, service, client)
        .map_err(|error| format!("connect to {service} as {client}: {error}"))
}

/// The error of an order that must be refused; an error when it was answered.
pub fn refused<T: std::fmt::Display, E>(result: Result<T, E>, what: &str) -> Step<E> {
    match result {
        Ok(reply) => Err(format!("{what} was not refused: {reply}")),
        Err(error) => Ok(error),
    }
}

/// The control token of this run of the app.
pub fn run_token(app: &RunningApp) -> Step<String> {
    must(
        "the run's token",
        crate::control::token::read_file(app.token_file()),
    )
}

/// Runs one named command on an app's public control door and returns its result.
pub fn public_command(
    service: &str,
    client: &str,
    name: &str,
    args: Value,
    deadline: Duration,
) -> Step<Value> {
    let client = connect_door(service, client)?;
    client.set_deadline(Some(deadline));
    let reply = must(
        &format!("the public command {name}"),
        client.call("command", json!({"name": name, "args": args})),
    )?;
    let inner = reply.get("result").cloned();
    Ok(inner.unwrap_or(reply))
}

/// The controls of the first-run legal gate, as CSS selectors.
#[derive(Debug, Clone, Copy)]
pub struct LegalGate<'a> {
    /// The gate itself; it leaves the page once agreed.
    pub gate: &'a str,
    pub agree: &'a str,
    /// The eligibility choice to take.
    pub eligibility: &'a str,
    pub checkbox: &'a str,
}

/// A running app and how long its window gets to answer.
pub struct AppDriver {
    running: RunningApp,
    ui_timeout: Duration,
    page_text_in_errors: bool,
}

impl Deref for AppDriver {
    type Target = RunningApp;

    fn deref(&self) -> &RunningApp {
        &self.running
    }
}

impl DerefMut for AppDriver {
    fn deref_mut(&mut self) -> &mut RunningApp {
        &mut self.running
    }
}

impl AppDriver {
    /// Launches `spec` (hidden, muted and ready as the spec says).
    pub fn launch(spec: OwnerLaunch, tracker: &Tracker, ui_timeout: Duration) -> Step<AppDriver> {
        let running = RunningApp::launch(spec, tracker)
            .map_err(|error| format!("launch the app: {error}"))?;
        Ok(AppDriver {
            running,
            ui_timeout,
            page_text_in_errors: false,
        })
    }

    /// Adds the tail of the page text to a failed wait. Only for a journey with no secret on screen.
    pub fn page_text_in_errors(mut self) -> Self {
        self.page_text_in_errors = true;
        self
    }

    /// How long the window gets to answer.
    pub fn ui_timeout(&self) -> Duration {
        self.ui_timeout
    }

    pub fn page_text(&self) -> String {
        match self.running.dom(&Locator::css("body"), false, None) {
            Ok(reply) => reply
                .matches
                .into_iter()
                .next()
                .map_or_else(String::new, |found| found.text),
            Err(error) => format!("<page unreadable: {error}>"),
        }
    }

    pub fn count(&self, css: &str) -> Step<u64> {
        dom::count(&self.running, &Locator::css(css))
    }

    /// The text of the first element at `css`. The caller decides what it does with the text; it is never printed here.
    pub fn text_of(&self, css: &str) -> Step<String> {
        let locator = Locator::css(css);
        self.running
            .dom(&locator, false, None)
            .map_err(|error| format!("read {}: {error}", locator.describe()))?
            .matches
            .into_iter()
            .next()
            .map(|found| found.text)
            .ok_or_else(|| format!("{} is not on the page", locator.describe()))
    }

    pub fn press(&self, css: &str) -> Step<()> {
        dom::press(&self.running, css)
    }

    /// Types `text` into the control at `css`, after a click gives it focus.
    pub fn type_into(&self, css: &str, text: &str) -> Step<()> {
        self.press(css)?;
        must(
            &format!("type into {css}"),
            self.running.type_text(text, None),
        )
    }

    /// Chooses `label` in the native select at `css`: the select takes focus from a click and the label is typed, so the
    /// browser selects the matching option. The option the select then holds is read back and must be `label`.
    pub fn choose_option(&self, css: &str, label: &str) -> Step<()> {
        self.type_into(css, label)?;
        let held = self.text_of(&format!("{css} option:checked"))?;
        if held.trim() != label {
            return Err(format!("{css} holds `{}`, not `{label}`", held.trim()));
        }
        Ok(())
    }

    /// Presses a navigation control and waits for its screen.
    pub fn go_to(&self, nav: &str, screen: &str) -> Step<()> {
        self.press(nav)?;
        self.wait_present(screen)
    }

    pub fn wait_ui(&self, spec: WaitSpec) -> Step<()> {
        let spec = spec.timeout(self.ui_timeout);
        self.running
            .wait_for(&spec, None)
            .map(|_| ())
            .map_err(|error| {
                if self.page_text_in_errors {
                    format!(
                        "{error}; page text: {}",
                        crate::util::tail(&self.page_text(), 600)
                    )
                } else {
                    error.to_string()
                }
            })
    }

    pub fn wait_state(&self, css: &str, state: WaitState) -> Step<()> {
        self.wait_ui(WaitSpec::new(WaitTarget::One(Locator::css(css)), state))
    }

    pub fn wait_present(&self, css: &str) -> Step<()> {
        self.wait_state(css, WaitState::Present)
    }

    pub fn wait_text(&self, css: &str) -> Step<()> {
        self.wait_ui(WaitSpec::text_non_empty(Locator::css(css)))
    }

    fn is_checked(&self, css: &str) -> Step<bool> {
        let locator = Locator::css(css);
        let found = self
            .running
            .dom_one(&locator, None)
            .map_err(|error| format!("read {}: {error}", locator.describe()))?;
        Ok(found.state.checked == Some(true))
    }

    /// Choose the eligibility basis, tick the agreement and agree; returns once the gate has closed.
    pub fn accept_legal_gate(&self, legal: &LegalGate<'_>) -> Step<()> {
        self.wait_present(legal.agree)?;
        for css in [legal.eligibility, legal.checkbox] {
            for _ in 0..5 {
                if self.is_checked(css)? {
                    break;
                }
                self.press(css)?;
            }
            self.wait_state(css, WaitState::Checked)?;
        }
        self.wait_state(legal.agree, WaitState::Enabled)?;
        self.press(legal.agree)?;
        wait_until("the legal gate to close", self.ui_timeout, || {
            Ok((self.count(legal.gate)? == 0).then_some(()))
        })
    }

    /// When the gate is on the page now: accept it, then press setup's finish step.
    pub fn accept_legal_gate_if_shown(&self, legal: &LegalGate<'_>, finish: &str) -> Step<()> {
        if self.count(legal.gate)? == 0 {
            return Ok(());
        }
        self.accept_legal_gate(legal)?;
        self.wait_present(finish)?;
        self.press(finish)
    }

    /// The first-run path: waits for the gate or the main view, passes the gate and setup's finish step if the gate is
    /// shown, then waits for `main`.
    pub fn enter_main_view(&self, legal: &LegalGate<'_>, finish: &str, main: &str) -> Step<()> {
        self.wait_ui(WaitSpec::any_of(
            vec![Locator::css(legal.agree), Locator::css(main)],
            WaitState::Present,
        ))?;
        self.accept_legal_gate_if_shown(legal, finish)?;
        self.wait_present(main)
    }

    /// The owner door answers in an owner session and for the app that was launched.
    pub fn assert_healthy(&self) -> Step<()> {
        let health = self
            .running
            .health(None)
            .map_err(|error| format!("owner door health: {error}"))?;
        let app = self.running.spec().app.as_str();
        if !health.owner_session {
            return Err("the owner door did not report an owner session".to_owned());
        }
        if health.app != app {
            return Err(format!(
                "the owner door answers for `{}`, not `{app}`",
                health.app
            ));
        }
        Ok(())
    }

    /// Every control on screen has an accessible name. A truncated tree fails: its names were not all read. `place` names
    /// the screen in the error.
    pub fn assert_controls_named(&self, place: &str) -> Step<()> {
        let tree = must("read the accessibility tree", self.owner().ax(None, None))?;
        controls_named(place, &tree.nodes, tree.truncated)
    }

    pub fn stop_checked(&mut self) -> Step<QuitReport> {
        let report = self
            .running
            .quit()
            .map_err(|error| format!("stop the app: {error}"))?;
        if !(report.process_gone && report.endpoint_closed) {
            return Err(format!(
                "app pid {} not fully stopped (process_gone={}, endpoint_closed={})",
                report.pid, report.process_gone, report.endpoint_closed
            ));
        }
        Ok(report)
    }
}

fn controls_named(place: &str, nodes: &[Value], truncated: bool) -> Step<()> {
    if truncated {
        return Err(
            "the accessibility tree was truncated, so the names were not fully read".to_owned(),
        );
    }
    let unnamed = unnamed_controls(nodes);
    if unnamed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} control(s) in {place} have no accessible name; roles: {}",
        unnamed.len(),
        unnamed.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_until_returns_the_value_or_the_last_probe_error() {
        let mut calls = 0;
        let value = wait_until("value", Duration::from_secs(5), || {
            calls += 1;
            Ok((calls == 2).then_some(calls))
        });
        assert_eq!(value, Ok(2));
        let error =
            wait_until::<()>("thing", Duration::ZERO, || Err("not yet".to_owned())).unwrap_err();
        assert!(
            error.starts_with("thing: timed out") && error.ends_with("last: not yet"),
            "{error}"
        );
    }

    #[test]
    fn an_answered_order_was_not_refused() {
        assert_eq!(refused::<u8, &str>(Err("no"), "eval"), Ok("no"));
        assert_eq!(
            refused::<u8, &str>(Ok(1), "eval"),
            Err("eval was not refused: 1".to_owned())
        );
    }

    #[test]
    fn must_names_the_step() {
        assert_eq!(must::<(), _>("open", Err("no")), Err("open: no".to_owned()));
    }

    #[test]
    fn a_control_without_a_name_is_reported_by_role_and_a_truncated_tree_is_refused() {
        let named = serde_json::json!({"role": "button", "name": "Save"});
        let bare = serde_json::json!({"role": "textbox", "name": " "});
        let text = serde_json::json!({"role": "paragraph", "name": ""});
        assert_eq!(
            controls_named("the form", &[named.clone(), text.clone()], false),
            Ok(())
        );
        let failed = controls_named("the form", &[named.clone(), bare, text], false);
        assert_eq!(
            failed,
            Err("1 control(s) in the form have no accessible name; roles: textbox".to_owned())
        );
        assert!(controls_named("the form", &[named], true).is_err());
    }
}
