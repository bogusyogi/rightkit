//! Shared lifecycle tests: a fake backend, no platform dependencies.

use super::backend::{
    classify_post_observation, Backend, CommandOutcome, Lifecycle, Observation, Observed,
};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex as StdMutex};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FakePlayer(pub(crate) &'static str);

#[test]
fn postprobe_requires_expected_state_and_same_identity() {
    let intended = FakePlayer("a");
    let paused = Observed {
        player: intended.clone(),
        playing: false,
    };
    let still_playing = Observed {
        player: intended.clone(),
        playing: true,
    };
    let other = Observed {
        player: FakePlayer("b"),
        playing: false,
    };

    assert_eq!(
        classify_post_observation(&intended, false, Some(&paused)),
        CommandOutcome::Confirmed
    );
    assert_eq!(
        classify_post_observation(&intended, false, Some(&still_playing)),
        CommandOutcome::Ambiguous
    );
    assert_eq!(
        classify_post_observation(&intended, false, Some(&other)),
        CommandOutcome::Rejected
    );
    assert_eq!(
        classify_post_observation::<FakePlayer>(&intended, false, None),
        CommandOutcome::Ambiguous
    );
}

#[derive(Default)]
pub(crate) struct FakeState {
    /// (player, playing) pairs the OS "reports".
    pub(crate) players: Vec<(FakePlayer, bool)>,
    pause_calls: Vec<FakePlayer>,
    play_calls: Vec<FakePlayer>,
    /// Player keeps reporting itself as playing after pause.
    ignores_pause: bool,
    /// Pause command "fails" for this player.
    pause_fails_for: Option<FakePlayer>,
    /// Pause command is accepted but post-confirmation is unavailable.
    pause_ambiguous_for: Option<FakePlayer>,
    /// Play command remains unconfirmed to exercise one-shot handling.
    play_ambiguous_for: Option<FakePlayer>,
    /// Observation probe fails.
    observe_fails: bool,
    observe_calls: usize,
    /// Told about every play command, so a test can wait for the worker.
    pub(crate) on_play: Option<Sender<FakePlayer>>,
}

#[derive(Clone)]
pub(crate) struct FakeBackend {
    pub(crate) state: Arc<StdMutex<FakeState>>,
}

impl FakeBackend {
    pub(crate) fn new(players: &[(&'static str, bool)]) -> Self {
        FakeBackend {
            state: Arc::new(StdMutex::new(FakeState {
                players: players.iter().map(|(n, p)| (FakePlayer(n), *p)).collect(),
                ..Default::default()
            })),
        }
    }

    fn set_players(&self, players: &[(&'static str, bool)]) {
        self.state.lock().unwrap().players =
            players.iter().map(|(n, p)| (FakePlayer(n), *p)).collect();
    }

    pub(crate) fn play_calls(&self) -> Vec<FakePlayer> {
        self.state.lock().unwrap().play_calls.clone()
    }

    pub(crate) fn pause_calls(&self) -> Vec<FakePlayer> {
        self.state.lock().unwrap().pause_calls.clone()
    }

    fn observe_calls(&self) -> usize {
        self.state.lock().unwrap().observe_calls
    }
}

impl Backend for FakeBackend {
    type Player = FakePlayer;

    fn observe(&self) -> Observation<FakePlayer> {
        let (players, fails) = {
            let mut state = self.state.lock().unwrap();
            state.observe_calls += 1;
            (state.players.clone(), state.observe_fails)
        };
        if fails {
            return Observation::Unavailable;
        }
        Observation::Complete(
            players
                .into_iter()
                .map(|(player, playing)| Observed { player, playing })
                .collect(),
        )
    }

    fn pause(&self, player: &FakePlayer) -> CommandOutcome {
        let mut state = self.state.lock().unwrap();
        state.pause_calls.push(player.clone());
        if state.pause_fails_for.as_ref() == Some(player) {
            return CommandOutcome::Rejected;
        }
        if !state.ignores_pause {
            for entry in state.players.iter_mut() {
                if &entry.0 == player {
                    entry.1 = false;
                }
            }
        }
        if state.pause_ambiguous_for.as_ref() == Some(player) {
            CommandOutcome::Ambiguous
        } else {
            CommandOutcome::Confirmed
        }
    }

    fn play(&self, player: &FakePlayer) -> CommandOutcome {
        let mut state = self.state.lock().unwrap();
        state.play_calls.push(player.clone());
        let ambiguous = state.play_ambiguous_for.as_ref() == Some(player);
        for entry in state.players.iter_mut() {
            if &entry.0 == player && !ambiguous {
                entry.1 = true;
            }
        }
        if let Some(on_play) = &state.on_play {
            let _ = on_play.send(player.clone());
        }
        if ambiguous {
            CommandOutcome::Ambiguous
        } else {
            CommandOutcome::Confirmed
        }
    }
}

#[test]
fn start_pauses_only_when_playing() {
    let lifecycle = Lifecycle::new(FakeBackend::new(&[("a", false)]));
    lifecycle.begin("s1");
    assert!(lifecycle.backend.pause_calls().is_empty());

    let lifecycle = Lifecycle::new(FakeBackend::new(&[("a", true)]));
    lifecycle.begin("s1");
    assert_eq!(lifecycle.backend.pause_calls(), vec![FakePlayer("a")]);
}

#[test]
fn start_pauses_every_playing_player_and_skips_a_failed_one() {
    let backend = FakeBackend::new(&[("a", true), ("b", true), ("c", true)]);
    backend.state.lock().unwrap().pause_fails_for = Some(FakePlayer("b"));
    let lifecycle = Lifecycle::new(backend);
    lifecycle.begin("s1");
    assert_eq!(
        lifecycle.backend.pause_calls(),
        vec![FakePlayer("a"), FakePlayer("b"), FakePlayer("c")]
    );
    lifecycle
        .backend
        .set_players(&[("a", false), ("b", true), ("c", false)]);
    lifecycle.restore_for_session("s1");
    // b was never ours (pause failed), so only a and c resume.
    assert_eq!(
        lifecycle.backend.play_calls(),
        vec![FakePlayer("a"), FakePlayer("c")]
    );
}

#[test]
fn start_pauses_a_player_that_ignores_pause_only_once() {
    let backend = FakeBackend::new(&[("a", true)]);
    backend.state.lock().unwrap().ignores_pause = true;
    let lifecycle = Lifecycle::new(backend);
    lifecycle.begin("s1");
    lifecycle.begin("s2");
    assert_eq!(lifecycle.backend.pause_calls(), vec![FakePlayer("a")]);
    lifecycle.restore_any();
    // Still reported as playing, so nothing to resume.
    assert!(lifecycle.backend.play_calls().is_empty());
}

#[test]
fn stop_plays_only_what_it_paused_and_only_if_still_observed() {
    let lifecycle = Lifecycle::new(FakeBackend::new(&[("a", true)]));
    lifecycle.begin("s1");
    // Now-playing switched to another app: our player is not observed,
    // so a play command (which on macOS would hit "other") is withheld.
    lifecycle.backend.set_players(&[("other", false)]);
    lifecycle.restore_for_session("s1");
    assert!(lifecycle.backend.play_calls().is_empty());

    // Our player observed and paused: resume it.
    let lifecycle = Lifecycle::new(FakeBackend::new(&[("a", true)]));
    lifecycle.begin("s1");
    lifecycle.restore_for_session("s1");
    assert_eq!(lifecycle.backend.play_calls(), vec![FakePlayer("a")]);
}

#[test]
fn stop_withholds_play_when_observation_fails() {
    let lifecycle = Lifecycle::new(FakeBackend::new(&[("a", true)]));
    lifecycle.begin("s1");
    lifecycle.backend.state.lock().unwrap().observe_fails = true;
    lifecycle.restore_for_session("s1");
    assert!(lifecycle.backend.play_calls().is_empty());
    // No positive probe arrived during this bounded stop path.
    assert!(lifecycle.paused.lock().unwrap().is_empty());
    assert_eq!(lifecycle.backend.observe_calls(), 3);
}

#[test]
fn ambiguous_pause_is_retained_and_restored_after_identity_reappears() {
    let backend = FakeBackend::new(&[("a", true)]);
    backend.state.lock().unwrap().pause_ambiguous_for = Some(FakePlayer("a"));
    let lifecycle = Lifecycle::new(backend.clone());
    lifecycle.begin("s1");
    assert_eq!(lifecycle.paused.lock().unwrap().len(), 1);

    lifecycle.restore_for_session("s1");
    assert_eq!(backend.play_calls(), vec![FakePlayer("a")]);
    assert!(lifecycle.paused.lock().unwrap().is_empty());
}

#[test]
fn pending_pause_still_playing_is_not_resumed() {
    let backend = FakeBackend::new(&[("a", true)]);
    {
        let mut state = backend.state.lock().unwrap();
        state.pause_ambiguous_for = Some(FakePlayer("a"));
        state.ignores_pause = true;
    }
    let lifecycle = Lifecycle::new(backend.clone());
    lifecycle.begin("s1");

    lifecycle.restore_for_session("s1");
    assert!(backend.play_calls().is_empty());
    assert!(lifecycle.paused.lock().unwrap().is_empty());
}

#[test]
fn ambiguous_restore_consumes_one_shot_resume_authorization() {
    let backend = FakeBackend::new(&[("a", true)]);
    let lifecycle = Lifecycle::new(backend.clone());
    lifecycle.begin("s1");
    backend.state.lock().unwrap().play_ambiguous_for = Some(FakePlayer("a"));

    lifecycle.restore_for_session("s1");
    assert_eq!(backend.play_calls(), vec![FakePlayer("a")]);
    // Restore dispatch is one-shot even when post-confirmation is
    // ambiguous; retrying could undo a user's later pause.
    assert!(lifecycle.paused.lock().unwrap().is_empty());
}

#[test]
fn stop_with_nothing_paused_is_a_no_op() {
    let lifecycle = Lifecycle::new(FakeBackend::new(&[]));
    lifecycle.restore_for_session("s1");
    assert!(lifecycle.backend.play_calls().is_empty());
}

#[test]
fn stop_skips_play_when_already_playing_again() {
    let lifecycle = Lifecycle::new(FakeBackend::new(&[("a", true)]));
    lifecycle.begin("s1");
    // User resumed it themselves before we got to restore.
    lifecycle.backend.set_players(&[("a", true)]);
    lifecycle.restore_for_session("s1");
    assert!(lifecycle.backend.play_calls().is_empty());
}

#[test]
fn restore_any_plays_whatever_any_session_paused() {
    let lifecycle = Lifecycle::new(FakeBackend::new(&[("a", true)]));
    lifecycle.begin("s1");
    lifecycle.backend.set_players(&[("a", false), ("b", true)]);
    lifecycle.begin("s2");
    lifecycle.restore_any();
    let mut played = lifecycle.backend.play_calls();
    played.sort_by_key(|p| p.0);
    assert_eq!(played, vec![FakePlayer("a"), FakePlayer("b")]);
    assert!(lifecycle.paused.lock().unwrap().is_empty());
}

#[test]
fn second_start_for_new_session_does_not_lose_the_old_record() {
    let lifecycle = Lifecycle::new(FakeBackend::new(&[("a", true)]));
    lifecycle.begin("s1");
    lifecycle.begin("s2");
    let sessions: Vec<String> = lifecycle
        .paused
        .lock()
        .unwrap()
        .iter()
        .map(|record| record.session_id.clone())
        .collect();
    assert_eq!(sessions, vec!["s1".to_string()]);
}
