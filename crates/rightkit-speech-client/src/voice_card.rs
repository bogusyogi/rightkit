//! The voice card's state: frames of one utterance after another, de-duplicated by sequence,
//! with the phase taken from the route and the task state.

use serde::{Deserialize, Serialize};

use crate::{SessionEvent, SessionEventFrame, SessionRoute};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Listening,
    Hearing,
    Heard,
    Ran,
    Typed,
    Working,
    WaitingOnYou,
    WaitingDevice,
    Cancelling,
    Done,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub phase: Phase,
    pub words: String,
    pub utterance_id: Option<String>,
    pub route: Option<SessionRoute>,
    pub task_id: Option<String>,
    pub task_state: Option<String>,
    pub notice: Option<String>,
    pub seq: u64,
}

impl Default for Card {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            words: String::new(),
            utterance_id: None,
            route: None,
            task_id: None,
            task_state: None,
            notice: None,
            seq: 0,
        }
    }
}

pub fn phase_for_task_state(state: &str) -> Phase {
    match state {
        "accepted" | "leased" | "running" => Phase::Working,
        "waiting-user" => Phase::WaitingOnYou,
        "waiting-device" => Phase::WaitingDevice,
        "cancel-requested" => Phase::Cancelling,
        "succeeded" => Phase::Done,
        "failed" | "cancelled" | "uncertain" => Phase::Failed,
        _ => Phase::Unknown,
    }
}

impl Card {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn apply(&mut self, frame: &SessionEventFrame) -> bool {
        if frame.seq != 0 && frame.seq <= self.seq {
            return false;
        }
        if frame.seq != 0 {
            self.seq = frame.seq;
        }
        if let Some(id) = frame.utterance_id.as_ref().filter(|id| !id.is_empty()) {
            if self.utterance_id.as_deref() != Some(id.as_str()) {
                self.words.clear();
                self.route = None;
                self.task_id = None;
                self.task_state = None;
                self.notice = None;
                self.utterance_id = Some(id.clone());
            }
        }
        match &frame.event {
            SessionEvent::Listening => {
                self.words.clear();
                self.route = None;
                self.task_id = None;
                self.task_state = None;
                self.notice = None;
                self.phase = Phase::Listening;
            }
            SessionEvent::Partial { text } => {
                self.words.clone_from(text);
                self.phase = Phase::Hearing;
            }
            SessionEvent::Final { text } => {
                self.words.clone_from(text);
                self.phase = Phase::Heard;
            }
            SessionEvent::Routed { route } => {
                self.phase = match route {
                    SessionRoute::Command => Phase::Ran,
                    SessionRoute::Dictation => Phase::Typed,
                    SessionRoute::Handoff => Phase::Working,
                    SessionRoute::Other(_) => Phase::Heard,
                };
                self.route = Some(route.clone());
            }
            SessionEvent::TaskState { task_id, state } => {
                self.task_id = Some(task_id.clone());
                self.task_state = Some(state.clone());
                self.phase = phase_for_task_state(state);
            }
        }
        true
    }

    pub fn set_notice(&mut self, notice: Option<String>) {
        self.notice = notice;
    }
}
