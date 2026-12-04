//! The interview: which questions are due. Each area carries its questions as templates; an entry that is
//! missing is an unanswered question and a stale entry is a question again. The wording is the host's copy,
//! and the host decides how many to ask at once (the plan says "a few"; the number is an open point).

use crate::area::Area;
use crate::entry::{entry_id, OwnerConfirmation, Sensitivity, Source, State};
use crate::flow::review_date;
use crate::profile::{EntryInput, ProfileState, Proposal, ProposeOutcome, SetOutcome};
use crate::ProfileError;
use serde::{Deserialize, Serialize};

/// One question an area asks, filed under the key its answer will have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionTemplate {
    pub area: Area,
    pub key: String,
    pub prompt: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// No entry exists for the key.
    Unanswered,
    /// The entry is past its review date or a newer suggestion disagrees with it.
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub area: Area,
    pub key: String,
    /// The template's wording; `None` for a stale entry no template covers, which the host words itself.
    pub prompt: Option<String>,
    pub reason: Reason,
    /// How many suggestions wait for this entry. Their values are read with
    /// [`ProfileState::proposals_for`]; a suggestion is never an answer.
    pub pending_proposals: usize,
}

impl ProfileState {
    /// The questions due, stale ones first, then unanswered ones in template order, at most `limit`.
    pub fn questions(&self, templates: &[QuestionTemplate], limit: usize) -> Vec<Question> {
        let mut due = Vec::new();
        for entry in self.entries.values().filter(|e| e.state == State::Stale) {
            let prompt = templates
                .iter()
                .find(|t| t.area == entry.area && t.key == entry.key)
                .map(|t| t.prompt.clone());
            due.push(Question {
                area: entry.area,
                key: entry.key.clone(),
                prompt,
                reason: Reason::Stale,
                pending_proposals: self.proposals_for(entry.area, &entry.key).len(),
            });
        }
        for template in templates {
            if self
                .entries
                .contains_key(&entry_id(template.area, &template.key))
            {
                continue;
            }
            let already = due
                .iter()
                .any(|q: &Question| q.area == template.area && q.key == template.key);
            if already {
                continue;
            }
            due.push(Question {
                area: template.area,
                key: template.key.clone(),
                prompt: Some(template.prompt.clone()),
                reason: Reason::Unanswered,
                pending_proposals: self.proposals_for(template.area, &template.key).len(),
            });
        }
        due.truncate(limit);
        due
    }
}

pub const VOICE_SOURCE_REF: &str = "voice-interview";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskedQuestion {
    pub area: Area,
    pub key: String,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Typed,
    Voice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filed {
    Confirmed(SetOutcome),
    Proposed(ProposeOutcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterviewError {
    Paused,
    NoQuestion,
    NeedsOwner,
    Profile(ProfileError),
}

impl From<ProfileError> for InterviewError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterviewSession {
    pub queue: Vec<AskedQuestion>,
    pub position: usize,
    pub paused: bool,
}

fn asked(questions: Vec<Question>) -> Vec<AskedQuestion> {
    questions
        .into_iter()
        .map(|q| AskedQuestion {
            area: q.area,
            key: q.key,
            prompt: q.prompt,
        })
        .collect()
}

impl InterviewSession {
    pub fn start(state: &ProfileState, templates: &[QuestionTemplate], limit: usize) -> Self {
        Self {
            queue: asked(state.questions(templates, limit)),
            position: 0,
            paused: false,
        }
    }

    pub fn current(&self) -> Option<&AskedQuestion> {
        if self.paused {
            return None;
        }
        self.queue.get(self.position)
    }

    pub fn remaining(&self) -> usize {
        self.queue.len().saturating_sub(self.position)
    }

    pub fn is_done(&self) -> bool {
        self.position >= self.queue.len()
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self, state: &ProfileState, templates: &[QuestionTemplate], limit: usize) {
        let waiting = self.queue.get(self.position).cloned();
        let mut queue = asked(state.questions(templates, limit));
        if let Some(waiting) = waiting {
            if let Some(index) = queue
                .iter()
                .position(|q| q.area == waiting.area && q.key == waiting.key)
            {
                let item = queue.remove(index);
                queue.insert(0, item);
            }
        }
        self.queue = queue;
        self.position = 0;
        self.paused = false;
    }

    pub fn skip(&mut self) -> Result<(), InterviewError> {
        if self.paused {
            return Err(InterviewError::Paused);
        }
        if self.is_done() {
            return Err(InterviewError::NoQuestion);
        }
        self.position += 1;
        Ok(())
    }

    pub fn answer(
        &mut self,
        state: &mut ProfileState,
        channel: Channel,
        value: &str,
        owner: Option<&OwnerConfirmation>,
        now: i64,
    ) -> Result<Filed, InterviewError> {
        let question = self.current().ok_or(if self.paused {
            InterviewError::Paused
        } else {
            InterviewError::NoQuestion
        })?;
        let (area, key) = (question.area, question.key.clone());
        let filed = match channel {
            Channel::Voice => Filed::Proposed(state.propose(
                Proposal {
                    area,
                    key,
                    value: value.to_owned(),
                    source: Source::Memory,
                    source_ref: VOICE_SOURCE_REF.to_owned(),
                    true_from: None,
                    sensitivity: Sensitivity::Ordinary,
                },
                now,
            )?),
            Channel::Typed => {
                let owner = owner.ok_or(InterviewError::NeedsOwner)?;
                Filed::Confirmed(state.set_by_owner(
                    EntryInput {
                        area,
                        key,
                        value: value.to_owned(),
                        true_from: None,
                        review_by: Some(review_date(area, now)),
                        sensitivity: Sensitivity::Ordinary,
                    },
                    owner,
                    now,
                )?)
            }
        };
        self.position += 1;
        Ok(filed)
    }
}
