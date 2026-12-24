//! The home summary of a hover card: the latest thread messages, what waits on the person, the
//! running tasks, the devices and the voice state, read from the application's engine, trimmed,
//! and fetched again once stale. The host names the methods and limits and words the result.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The engine methods read.
pub struct Methods {
    pub thread: &'static str,
    pub needs: &'static str,
    pub tasks: &'static str,
    pub devices: &'static str,
    pub voice: &'static str,
}

/// How much of each is read and shown.
pub struct Limits {
    /// Thread messages shown, the latest ones.
    pub messages: usize,
    /// Characters of a message or of the voice words.
    pub excerpt_chars: usize,
    pub needs: usize,
    pub tasks: usize,
    /// Characters of a need or task title.
    pub title_chars: usize,
    /// The age at which a summary is fetched again.
    pub stale: Duration,
}

pub struct Spec {
    pub methods: Methods,
    pub limits: Limits,
    pub thread_name: &'static str,
}

pub trait Host: Sync {
    /// The engine's reply, `None` when the call failed.
    fn call(&self, method: &str, params: Value) -> Option<Value>;
    /// `text` cut to about `chars` characters.
    fn excerpt(&self, text: &str, chars: usize) -> String;
    /// The heading of a need of this kind that states no purpose.
    fn need_heading(&self, kind: &str) -> &'static str;
    /// Whether the engine runs, so a fetch is worth making.
    fn ready(&self) -> bool;
    /// A fetch landed.
    fn changed(&self);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub from_person: bool,
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Need {
    pub kind: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Listening,
    Hearing,
    Working,
    WaitingOnYou,
    Done,
    Heard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Voice {
    Notice(String),
    /// The phase and the words heard, empty when none.
    Phase(Phase, String),
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub messages: Vec<Message>,
    /// Title and state.
    pub tasks: Vec<(String, String)>,
    /// Devices online and devices known.
    pub devices: Option<(usize, usize)>,
    pub voice: Option<Voice>,
    /// How many wait, and the first of them.
    pub needs: Option<(usize, Vec<Need>)>,
}

pub struct Home {
    spec: Spec,
    host: &'static dyn Host,
    state: Mutex<(Snapshot, Option<Instant>)>,
    fetching: AtomicBool,
}

impl Home {
    pub const fn new(spec: Spec, host: &'static dyn Host) -> Self {
        Self {
            spec,
            host,
            state: Mutex::new((
                Snapshot {
                    messages: Vec::new(),
                    tasks: Vec::new(),
                    devices: None,
                    voice: None,
                    needs: None,
                },
                None,
            )),
            fetching: AtomicBool::new(false),
        }
    }

    fn state(&self) -> MutexGuard<'_, (Snapshot, Option<Instant>)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The summary as last fetched.
    pub fn snapshot(&self) -> Snapshot {
        self.state().0.clone()
    }

    /// Fetches on a thread of its own when the summary is stale, one fetch at a time.
    pub fn request_refresh(&'static self) {
        let stale = self
            .state()
            .1
            .is_none_or(|at| at.elapsed() >= self.spec.limits.stale);
        if !stale || !self.host.ready() || self.fetching.swap(true, Ordering::SeqCst) {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name(self.spec.thread_name.into())
            .spawn(|| self.refresh());
        if spawned.is_err() {
            self.fetching.store(false, Ordering::SeqCst);
        }
    }

    fn refresh(&self) {
        let messages = self.read_thread();
        let tasks = self.read_tasks();
        let devices = self.read_devices();
        let voice = self.read_voice();
        let needs = self.read_needs();
        let mut state = self.state();
        *state = (
            Snapshot {
                messages,
                tasks,
                devices,
                voice,
                needs,
            },
            Some(Instant::now()),
        );
        drop(state);
        self.fetching.store(false, Ordering::SeqCst);
        self.host.changed();
    }

    fn title(&self, text: &str) -> String {
        self.host
            .excerpt(text, self.spec.limits.title_chars)
            .replace(char::is_control, " ")
    }

    fn read_thread(&self) -> Vec<Message> {
        let shown = self.spec.limits.messages;
        let Some(reply) = self
            .host
            .call(self.spec.methods.thread, json!({"limit": shown}))
        else {
            return Vec::new();
        };
        let Some(rows) = reply.get("messages").and_then(Value::as_array) else {
            return Vec::new();
        };
        let start = rows.len().saturating_sub(shown);
        rows[start..]
            .iter()
            .filter_map(|message| {
                let text = message.get("body").and_then(Value::as_str)?;
                let author = message.get("author");
                let kind = author
                    .and_then(|a| a.get("kind"))
                    .or(author)
                    .and_then(Value::as_str);
                let from_person = matches!(kind, Some("person" | "user" | "owner"));
                let excerpt = self.host.excerpt(text, self.spec.limits.excerpt_chars);
                Some(Message {
                    from_person,
                    excerpt: excerpt.replace('\n', " "),
                })
            })
            .collect()
    }

    fn read_needs(&self) -> Option<(usize, Vec<Need>)> {
        let reply = self.host.call(self.spec.methods.needs, json!({}))?;
        let requests = reply.get("requests").and_then(Value::as_array)?;
        let shown = requests
            .iter()
            .take(self.spec.limits.needs)
            .map(|request| {
                let kind = request.get("kind").and_then(Value::as_str).unwrap_or("");
                let title = request
                    .get("purpose")
                    .and_then(Value::as_str)
                    .filter(|purpose| !purpose.is_empty())
                    .unwrap_or_else(|| self.host.need_heading(kind));
                Need {
                    kind: kind.to_string(),
                    title: self.title(title),
                }
            })
            .collect();
        Some((requests.len(), shown))
    }

    fn read_tasks(&self) -> Vec<(String, String)> {
        let shown = self.spec.limits.tasks;
        let Some(reply) = self
            .host
            .call(self.spec.methods.tasks, json!({"limit": shown}))
        else {
            return Vec::new();
        };
        let Some(rows) = reply.get("tasks").and_then(Value::as_array) else {
            return Vec::new();
        };
        rows.iter()
            .take(shown)
            .filter_map(|task| {
                let title = task
                    .get("title")
                    .or_else(|| task.get("goal"))
                    .and_then(Value::as_str)
                    .or_else(|| task.get("id").and_then(Value::as_str))?;
                let state = task.get("state").and_then(Value::as_str).unwrap_or("");
                Some((self.title(title), state.replace('_', " ")))
            })
            .collect()
    }

    fn read_devices(&self) -> Option<(usize, usize)> {
        let reply = self.host.call(self.spec.methods.devices, json!({}))?;
        let devices = reply.get("devices").and_then(Value::as_array)?;
        let online = devices
            .iter()
            .filter(|device| {
                device
                    .get("online")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
            .count();
        Some((online, devices.len()))
    }

    fn read_voice(&self) -> Option<Voice> {
        let reply = self.host.call(self.spec.methods.voice, json!({}))?;
        let phase = reply.get("phase").and_then(Value::as_str)?;
        let words = reply.get("words").and_then(Value::as_str).unwrap_or("");
        let notice = reply.get("notice").and_then(Value::as_str);
        if let Some(notice) = notice.filter(|text| !text.is_empty()) {
            return Some(Voice::Notice(notice.to_string()));
        }
        if phase == "idle" {
            return None;
        }
        let phase = match phase {
            "listening" => Phase::Listening,
            "hearing" => Phase::Hearing,
            "working" => Phase::Working,
            "waiting_on_you" => Phase::WaitingOnYou,
            "done" | "ran" | "typed" => Phase::Done,
            _ => Phase::Heard,
        };
        let excerpt = self
            .host
            .excerpt(words, self.spec.limits.excerpt_chars)
            .replace(char::is_control, " ");
        Some(Voice::Phase(phase, excerpt))
    }
}
