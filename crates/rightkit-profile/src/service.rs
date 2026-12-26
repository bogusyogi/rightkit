//! The `profile.*` methods an app serves over its profile file. The app is the [`Host`]: it names
//! the state folder, reads its switches, asks its owner for approval and says what a specialist
//! may read. It also supplies the wording and interview questions ([`ServiceConfig`]).

use std::path::PathBuf;
use std::sync::Mutex;

use rightkit_time::{unix_millis_now, Date};
use serde_json::{json, Value};

use crate::flow::{
    apply_remote, date_after, entries_json, proposal_source, proposals_json, question_limit,
    questions_json, remove_by_target, review_date, review_days, set_outcome_name, stale_count,
    task_areas,
};
use crate::store::{self, StoreError};
use crate::sync_row::{rows as profile_rows, SyncRow};
use crate::{
    Area, Entry, EntryInput, OwnerConfirmation, ProfileError, ProfileState, Proposal,
    ProposeOutcome, QuestionTemplate, Sensitivity, Switches,
};

pub const METHODS: &[&str] = &[
    "profile.status",
    "profile.card",
    "profile.propose",
    "profile.confirm.request",
    "profile.confirm.commit",
    "profile.list",
    "profile.questions",
    "profile.answer",
    "profile.reject",
];

pub const OWNER_METHODS: &[&str] = &[
    "profile.list",
    "profile.questions",
    "profile.answer",
    "profile.reject",
];

static CHANGE: Mutex<()> = Mutex::new(());

/// Why a method did nothing.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

type Result<T> = std::result::Result<T, Refusal>;

/// The app's profile settings as they stand now.
pub struct Access {
    pub enabled: bool,
    pub switches: Switches,
    /// Why the profile may not be used; `None` when it may.
    pub denied: Option<Refusal>,
}

impl Access {
    fn require(&self) -> Result<()> {
        match &self.denied {
            Some(refusal) => Err(refusal.clone()),
            None => Ok(()),
        }
    }
}

/// What the service asks of the app.
pub trait Host {
    /// The folder that holds the profile, or `None` when there is no state folder.
    fn dir(&self) -> Option<PathBuf>;
    fn access(&self) -> Access;
    /// Files an approval request for the owner and returns its id.
    fn request_approval(&self, tool: &str, bind: &str, summary: &str) -> Result<String>;
    /// Spends the owner's approval of `request`, or refuses.
    fn take_approval(&self, tool: &str, bind: &str, request: &str, summary: &str) -> Result<()>;
    /// The area slugs `specialist` is granted, and whether its grants could be read. Refuses a
    /// specialist that may not run.
    fn specialist_areas(&self, specialist: &str) -> Result<(Vec<String>, bool)>;
}

/// The client labels of the surfaces the owner acts from. The hub, the notch and the paired phone
/// take an answer; only the hub and the notch take a rejection.
#[derive(Clone, Copy)]
pub struct OwnerSurfaces<'a> {
    pub hub: &'a str,
    pub notch: &'a str,
    pub phone: &'a str,
}

impl OwnerSurfaces<'_> {
    fn answers(&self, label: &str) -> bool {
        label == self.phone || self.rejects(label)
    }

    fn rejects(&self, label: &str) -> bool {
        label == self.hub || label == self.notch
    }
}

/// The app's words and choices.
pub struct ServiceConfig<'a> {
    /// The tool name an approval of a proposal is filed under.
    pub approval_tool: &'a str,
    /// Heads the readable view written beside the profile file.
    pub view_intro: &'a str,
    /// Said when there is no state folder.
    pub no_state_folder: &'a str,
    /// The client labels of the owner's surfaces.
    pub owner: OwnerSurfaces<'a>,
    /// What a client that may not answer for the owner is told.
    pub answer_refused: &'a str,
    /// What a client that may not reject for the owner is told.
    pub reject_refused: &'a str,
    pub templates: &'a dyn Fn() -> Vec<QuestionTemplate>,
}

pub struct Service<'a> {
    pub host: &'a dyn Host,
    pub config: ServiceConfig<'a>,
}

fn store_refusal(error: StoreError) -> Refusal {
    match error {
        StoreError::Unreadable(why) => Refusal::new(
            "profile_unreadable",
            format!("the profile file could not be read, and was not changed: {why}"),
        ),
        StoreError::Write(why) => Refusal::new(
            "profile_write_failed",
            format!("the profile could not be saved: {why}"),
        ),
    }
}
fn text<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn need<'a>(params: &'a Value, key: &str) -> Result<&'a str> {
    text(params, key).ok_or_else(|| Refusal::new("invalid_request", format!("{key} is required")))
}

fn area_of(params: &Value) -> Result<Area> {
    let slug = need(params, "area")?;
    Area::from_slug(slug)
        .ok_or_else(|| Refusal::new("invalid_request", format!("unknown area `{slug}`")))
}

fn rejected(error: ProfileError) -> Refusal {
    Refusal::new("profile_invalid", error.to_string())
}

fn owner_proof(reference: String, now: i64) -> OwnerConfirmation {
    OwnerConfirmation {
        reference,
        confirmed_at: now,
    }
}

fn approval_facts(id: &str, proposal: &Entry) -> (String, String) {
    let value: String = proposal
        .value
        .chars()
        .take(300)
        .collect::<String>()
        .replace('\n', " ");
    let summary = format!(
        "Confirm for your profile: {}/{} = \"{}\" (proposed from {:?}{}).",
        proposal.area.slug(),
        proposal.key,
        value,
        proposal.source,
        if proposal.source_ref.is_empty() {
            String::new()
        } else {
            format!(": {}", proposal.source_ref)
        },
    );
    (id.to_owned(), summary)
}

impl Service<'_> {
    pub fn call(&self, label: &str, method: &str, params: &Value) -> Result<Value> {
        let access = self.host.access();
        if method == "profile.status" {
            return self.status(&access);
        }
        access.require()?;
        let now = unix_millis_now();
        match method {
            "profile.card" => self.card(&access, params, now),
            "profile.propose" => self.propose(params, now),
            "profile.confirm.request" => self.confirm_request(params),
            "profile.confirm.commit" => self.confirm_commit(params, now),
            "profile.list" => self.list(&access, now),
            "profile.questions" => self.questions(params, now),
            "profile.answer" => self.answer(label, params, now),
            "profile.reject" => self.reject(label, params, now),
            other => Err(Refusal::new(
                "unknown_method",
                format!("unknown method: {other}"),
            )),
        }
    }

    /// The rows to sync. Refused while the profile may not be used: an empty list would say that the
    /// owner deleted every entry.
    pub fn sync_rows(&self) -> Result<Vec<SyncRow>> {
        self.host.access().require()?;
        Ok(profile_rows(&self.load()?))
    }

    pub fn sync_apply(&self, rows: &[Vec<u8>]) -> Result<()> {
        self.host.access().require()?;
        let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.load()?;
        if apply_remote(&mut state, rows) {
            self.save(&state)?;
        }
        Ok(())
    }

    pub fn sync_remove(&self, derive: &dyn Fn(&str, &str) -> String, target: &str) -> Result<()> {
        self.host.access().require()?;
        let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.load()?;
        if remove_by_target(&mut state, derive, target) {
            self.save(&state)?;
        }
        Ok(())
    }

    /// The card for a task of `task_kind` as text; empty while the profile may not be used.
    pub fn card_text(&self, task_kind: &str) -> String {
        let access = self.host.access();
        if access.denied.is_some() {
            return String::new();
        }
        let Ok(state) = self.load() else {
            return String::new();
        };
        state
            .card(&task_areas(task_kind), access.switches)
            .to_text()
    }

    fn dir(&self) -> Result<PathBuf> {
        self.host
            .dir()
            .ok_or_else(|| Refusal::new("profile_unavailable", self.config.no_state_folder))
    }

    fn load(&self) -> Result<ProfileState> {
        store::load(&self.dir()?).map_err(store_refusal)
    }

    fn save(&self, state: &ProfileState) -> Result<()> {
        store::save(&self.dir()?, state, self.config.view_intro).map_err(store_refusal)
    }

    /// Loads the profile and saves the entries that just became stale. Takes `CHANGE`, so that save cannot
    /// overwrite an answer that landed in between.
    fn load_current(&self, now: i64) -> Result<ProfileState> {
        let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        self.load_marked(now)
    }

    /// As [`Self::load_current`], for a caller that already holds `CHANGE`.
    fn load_marked(&self, now: i64) -> Result<ProfileState> {
        let mut state = self.load()?;
        let today = Date::from_days(crate::flow::now_days(now));
        if !state.mark_stale(today, now).is_empty() {
            self.save(&state)?;
        }
        Ok(state)
    }

    fn status(&self, access: &Access) -> Result<Value> {
        let mut out = json!({
            "enabled": access.enabled,
            "switches": { "health": access.switches.health, "money": access.switches.money },
        });
        if !access.enabled {
            return Ok(out);
        }
        let state = self.load_current(unix_millis_now())?;
        out["entries"] = json!(state.entries.len());
        out["stale"] = json!(stale_count(&state));
        out["proposals"] = json!(state.proposals.len());
        Ok(out)
    }

    fn card(&self, access: &Access, params: &Value, now: i64) -> Result<Value> {
        if let Some(specialist) = params.get("specialist") {
            let specialist = specialist
                .as_str()
                .ok_or_else(|| Refusal::new("invalid_request", "specialist is not an id"))?;
            return self.specialist_card(access, specialist, now);
        }
        let kind = text(params, "task").unwrap_or("");
        let state = self.load_current(now)?;
        let card = state.card(&task_areas(kind), access.switches);
        Ok(json!({ "task": kind, "text": card.to_text(), "entries": card.entries.len() }))
    }

    fn specialist_card(&self, access: &Access, specialist: &str, now: i64) -> Result<Value> {
        let (areas, grants_read) = self.host.specialist_areas(specialist)?;
        let state = self.load_current(now)?;
        let card = state.card_for_grant(&areas, access.switches);
        Ok(json!({
            "specialist": specialist,
            "areas": areas,
            "grantsRead": grants_read,
            "text": card.to_text(),
            "entries": card.entries.len(),
        }))
    }

    fn propose(&self, params: &Value, now: i64) -> Result<Value> {
        let source = proposal_source(need(params, "source")?).ok_or_else(|| {
            Refusal::new(
                "invalid_request",
                "source is repository, mail or memory; the owner states values themself",
            )
        })?;
        let proposal = Proposal {
            area: area_of(params)?,
            key: need(params, "key")?.to_owned(),
            value: need(params, "value")?.to_owned(),
            source,
            source_ref: text(params, "sourceRef").unwrap_or("").to_owned(),
            true_from: text(params, "trueFrom").map(str::to_owned),
            sensitivity: Sensitivity::Ordinary,
        };
        let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.load_marked(now)?;
        let was_rejected = state.is_rejected(proposal.area, &proposal.key, &proposal.value);
        let outcome = state.propose(proposal, now).map_err(rejected)?;
        let answer = match outcome {
            ProposeOutcome::Stored {
                proposal_id,
                made_stale,
            } => {
                self.save(&state)?;
                json!({ "outcome": "stored", "proposalId": proposal_id, "madeStale": made_stale })
            }
            ProposeOutcome::AlreadyKnown => json!({ "outcome": "already_known" }),
            ProposeOutcome::Duplicate if was_rejected => json!({ "outcome": "rejected" }),
            ProposeOutcome::Duplicate => json!({ "outcome": "duplicate" }),
        };
        Ok(answer)
    }

    fn confirm_request(&self, params: &Value) -> Result<Value> {
        let id = need(params, "proposalId")?;
        let state = self.load()?;
        let proposal = state
            .proposals
            .get(id)
            .ok_or_else(|| Refusal::new("not_found", "no such proposal"))?;
        let (bind, summary) = approval_facts(id, proposal);
        let request = self
            .host
            .request_approval(self.config.approval_tool, &bind, &summary)?;
        Ok(json!({ "request": request, "summary": summary }))
    }

    fn confirm_commit(&self, params: &Value, now: i64) -> Result<Value> {
        let id = need(params, "proposalId")?;
        let request = need(params, "request")?;
        let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        let state = self.load_marked(now)?;
        let proposal = state
            .proposals
            .get(id)
            .ok_or_else(|| Refusal::new("not_found", "no such proposal"))?;
        let (bind, summary) = approval_facts(id, proposal);
        let area = proposal.area;
        let review_by = Some(review_date(area, now));
        let owner = owner_proof(format!("approval:{request}"), now);
        // Confirmed on a copy first, so a refusal here does not spend the owner's approval.
        let mut next = state.clone();
        let outcome = next.confirm(id, &owner, review_by, now).map_err(rejected)?;
        self.host
            .take_approval(self.config.approval_tool, &bind, request, &summary)?;
        self.save(&next)?;
        Ok(json!({ "confirmed": true, "outcome": set_outcome_name(outcome) }))
    }

    fn list(&self, access: &Access, now: i64) -> Result<Value> {
        let state = self.load_current(now)?;
        Ok(json!({
            "entries": entries_json(&state),
            "proposals": proposals_json(&state),
            "switches": { "health": access.switches.health, "money": access.switches.money },
        }))
    }

    fn questions(&self, params: &Value, now: i64) -> Result<Value> {
        let limit = question_limit(params.get("limit").and_then(Value::as_u64));
        let state = self.load_current(now)?;
        Ok(json!({ "questions": questions_json(&state, &(self.config.templates)(), limit) }))
    }

    fn answer(&self, label: &str, params: &Value, now: i64) -> Result<Value> {
        if !self.config.owner.answers(label) {
            return Err(Refusal::new(
                "owner_ui_required",
                self.config.answer_refused,
            ));
        }
        let area = area_of(params)?;
        let input = EntryInput {
            area,
            key: need(params, "key")?.to_owned(),
            value: need(params, "value")?.to_owned(),
            true_from: text(params, "trueFrom").map(str::to_owned),
            review_by: Some(date_after(now, review_days(area))),
            sensitivity: Sensitivity::Ordinary,
        };
        let owner = owner_proof(format!("owner-ui:{label}:{now}"), now);
        let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.load_marked(now)?;
        let outcome = state.set_by_owner(input, &owner, now).map_err(rejected)?;
        self.save(&state)?;
        Ok(json!({ "saved": true, "outcome": set_outcome_name(outcome) }))
    }

    fn reject(&self, label: &str, params: &Value, now: i64) -> Result<Value> {
        if !self.config.owner.rejects(label) {
            return Err(Refusal::new(
                "owner_ui_required",
                self.config.reject_refused,
            ));
        }
        let id = need(params, "proposalId")?;
        let owner = owner_proof(format!("owner-ui:{label}:{now}"), now);
        let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.load()?;
        state.reject(id, &owner).map_err(rejected)?;
        self.save(&state)?;
        Ok(json!({ "rejected": true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An app whose owner has switched the profile off.
    struct Off;

    impl Host for Off {
        fn dir(&self) -> Option<PathBuf> {
            None
        }
        fn access(&self) -> Access {
            Access {
                enabled: false,
                switches: Switches::default(),
                denied: Some(Refusal::new("profile_off", "the profile is off")),
            }
        }
        fn request_approval(&self, _: &str, _: &str, _: &str) -> Result<String> {
            Err(Refusal::new("unused", ""))
        }
        fn take_approval(&self, _: &str, _: &str, _: &str, _: &str) -> Result<()> {
            Err(Refusal::new("unused", ""))
        }
        fn specialist_areas(&self, _: &str) -> Result<(Vec<String>, bool)> {
            Err(Refusal::new("unused", ""))
        }
    }

    #[test]
    fn a_profile_that_is_off_does_not_tell_sync_that_it_is_empty() {
        let service = Service {
            host: &Off,
            config: ServiceConfig {
                approval_tool: "",
                view_intro: "",
                no_state_folder: "",
                owner: OwnerSurfaces {
                    hub: "hub",
                    notch: "notch",
                    phone: "phone",
                },
                answer_refused: "",
                reject_refused: "",
                templates: &Vec::new,
            },
        };
        let refused = service.sync_rows().expect_err("refused");
        assert_eq!(refused.code, "profile_off");
    }

    #[test]
    fn the_phone_answers_and_only_the_hub_and_notch_reject() {
        let owner = OwnerSurfaces {
            hub: "hub",
            notch: "notch",
            phone: "phone",
        };
        for label in ["hub", "notch", "phone"] {
            assert!(owner.answers(label), "{label}");
        }
        assert!(owner.rejects("hub") && owner.rejects("notch"));
        assert!(!owner.rejects("phone"));
        for label in ["cli", "", "hub-other"] {
            assert!(!owner.answers(label) && !owner.rejects(label), "{label}");
        }
    }

    /// A host with a state folder that counts the approvals it spends.
    struct Folder {
        dir: PathBuf,
        spent: std::cell::Cell<usize>,
    }

    impl Host for Folder {
        fn dir(&self) -> Option<PathBuf> {
            Some(self.dir.clone())
        }
        fn access(&self) -> Access {
            Access {
                enabled: true,
                switches: Switches::default(),
                denied: None,
            }
        }
        fn request_approval(&self, _: &str, _: &str, _: &str) -> Result<String> {
            Err(Refusal::new("unused", ""))
        }
        fn take_approval(&self, _: &str, _: &str, _: &str, _: &str) -> Result<()> {
            self.spent.set(self.spent.get() + 1);
            Ok(())
        }
        fn specialist_areas(&self, _: &str) -> Result<(Vec<String>, bool)> {
            Err(Refusal::new("unused", ""))
        }
    }

    #[test]
    fn a_commit_the_profile_refuses_does_not_spend_the_approval() {
        use crate::entry::{entry_id, Source, State};
        use crate::profile::proposal_id;

        let dir = std::env::temp_dir().join(format!(
            "rightkit-profile-commit-refusal-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let proposal = Entry {
            id: entry_id(Area::Work, "role"),
            area: Area::Work,
            key: "role".to_owned(),
            value: "Engineer".to_owned(),
            source: Source::Mail,
            source_ref: String::new(),
            true_from: None,
            state: State::Proposed,
            sensitivity: Sensitivity::Ordinary,
            review_by: None,
            created_at: 1,
            updated_at: 1,
            history: Vec::new(),
            confirmation: None,
        };
        let key = proposal_id(&proposal.id, &proposal.value);
        let mut state = ProfileState::default();
        state.proposals.insert(key.clone(), proposal);
        store::save(&dir, &state, "").expect("save");

        let folder = Folder {
            dir: dir.clone(),
            spent: std::cell::Cell::new(0),
        };
        let service = Service {
            host: &folder,
            config: ServiceConfig {
                approval_tool: "",
                view_intro: "",
                no_state_folder: "",
                owner: OwnerSurfaces {
                    hub: "hub",
                    notch: "notch",
                    phone: "phone",
                },
                answer_refused: "",
                reject_refused: "",
                templates: &Vec::new,
            },
        };
        // An approval reference longer than the profile accepts: the confirmation is refused.
        let request = "r".repeat(200);
        let params = json!({ "proposalId": key, "request": request });
        let refused = service.call("hub", "profile.confirm.commit", &params);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refused.is_err());
        assert_eq!(folder.spent.get(), 0);
    }
}
