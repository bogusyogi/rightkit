//! The running switcher behind the card: the list it holds, when it asks for a fresh one, and a
//! press from working to its result. The host runs the commands and words the states.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use crate::switcher::{self, Phase, RESULT_SHOWN, Slot};

/// Which press failed, for the host's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Switch,
    Add,
}

/// What the switcher asks of its host.
pub trait SwitcherHost: Sync {
    /// Runs the host's command line with `args` and returns what it printed.
    fn run(&self, args: &[&str]) -> Option<Vec<u8>>;
    /// The card changed.
    fn changed(&self);
    /// A press ended in `result`.
    fn ended(&self, result: &Phase);
    fn working_switch(&self, slot: &str) -> String;
    fn working_add(&self) -> String;
    fn failed(&self, press: Press) -> String;
}

struct State {
    slots: Vec<Slot>,
    loaded: Option<Instant>,
    refreshing: bool,
    phase: Phase,
    run: u64,
}

pub struct Switcher<H: SwitcherHost + 'static> {
    host: H,
    state: Mutex<State>,
}

impl<H: SwitcherHost + 'static> Switcher<H> {
    pub const fn new(host: H) -> Self {
        Self {
            host,
            state: Mutex::new(State {
                slots: Vec::new(),
                loaded: None,
                refreshing: false,
                phase: Phase::Idle,
                run: 0,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the card shows now; asks for a fresh list in the background when this one is old.
    pub fn view(&'static self) -> (Vec<Slot>, Phase) {
        let (slots, phase, stale) = {
            let s = self.state();
            let stale = s
                .phase
                .wants_refresh(s.refreshing, s.loaded.map(|at| at.elapsed()));
            (s.slots.clone(), s.phase.clone(), stale)
        };
        if stale {
            self.refresh();
        }
        (slots, phase)
    }

    fn refresh(&'static self) {
        self.state().refreshing = true;
        let spawned = std::thread::Builder::new()
            .name("claude-desktop-list".into())
            .spawn(move || {
                let listed = self.host.run(&["claude", "desktop", "list", "--json"]);
                let mut s = self.state();
                s.refreshing = false;
                s.loaded = Some(Instant::now());
                if let Some((slots, waiting)) = listed.as_deref().and_then(switcher::read_list) {
                    s.slots = slots;
                    s.phase = std::mem::replace(&mut s.phase, Phase::Idle).after_list(waiting);
                }
                drop(s);
                self.host.changed();
            });
        if spawned.is_err() {
            self.state().refreshing = false;
        }
    }

    fn start(&'static self, press: Press, working: String, args: Vec<String>) {
        let run_id = {
            let mut s = self.state();
            if matches!(s.phase, Phase::Working(_)) {
                return;
            }
            s.phase = Phase::Working(working);
            s.run += 1;
            s.run
        };
        self.host.changed();
        let spawned = std::thread::Builder::new()
            .name("claude-desktop".into())
            .spawn(move || {
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                let answer = self.host.run(&refs);
                let result = self.result(press, answer.as_deref());
                self.host.ended(&result);
                {
                    let mut s = self.state();
                    s.phase = result.clone();
                    s.loaded = None;
                }
                self.host.changed();
                if matches!(result, Phase::Failed(_)) {
                    rightkit_wait::named("claude switch result shown").settle(RESULT_SHOWN);
                    let mut s = self.state();
                    if s.run == run_id && s.phase == result {
                        s.phase = Phase::Idle;
                        drop(s);
                        self.host.changed();
                    }
                }
            });
        if spawned.is_err() {
            self.state().phase = Phase::Failed(self.host.failed(Press::Switch));
        }
    }

    fn result(&self, press: Press, answer: Option<&[u8]>) -> Phase {
        match press {
            Press::Switch if switcher::switch_succeeded(answer) => Phase::Idle,
            Press::Add if switcher::add_waiting(answer) => Phase::Waiting(String::new()),
            press => Phase::Failed(self.host.failed(press)),
        }
    }

    /// Opens Claude on `slot`; ignored while a press is working.
    pub fn switch(&'static self, slot: &str) {
        let args = ["claude", "desktop", "switch", slot, "--json"]
            .map(String::from)
            .to_vec();
        self.start(Press::Switch, self.host.working_switch(slot), args);
    }

    /// Adds an account under the first unused name.
    pub fn add(&'static self) {
        let taken: Vec<String> = self.state().slots.iter().map(|s| s.slot.clone()).collect();
        let name = switcher::next_account_name(&taken);
        let args = ["claude", "desktop", "add", name.as_str(), "--json"]
            .map(String::from)
            .to_vec();
        self.start(Press::Add, self.host.working_add(), args);
    }
}
