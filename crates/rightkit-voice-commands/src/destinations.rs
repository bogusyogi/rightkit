//! Destinations: a spoken name maps to a URL, an app or a path, and a chain of up to four steps
//! ("open Chrome and go to my DAM Designs dashboard") runs against the host.
//!
//! The registry is data the host persists (it serialises). A name is matched exactly, then by
//! alias, then fuzzily (an edit-distance budget scaled to the name, accepted only when one name is
//! clearly nearest). A name nothing matches is asked for once by the host and saved. Actions stay
//! typed: the crate never builds a shell string, and a URL is accepted only as `http` or `https`.
//! The grammar adds "play X", "open X in Y" and "go to X" to what [`crate::compound`] understands.

use serde::{Deserialize, Serialize};

use crate::command_recognition::{edit_distance, recognize_command};
use crate::compound::{
    classify, run_plan, split_parts, words, CompoundHost, CompoundOutcome, Step,
};

/// Most steps one spoken chain may have.
pub const MAX_CHAIN_STEPS: usize = 4;
const OPEN_VERBS: &[&[&str]] = &[&["go", "to"], &["navigate", "to"], &["open"], &["visit"]];
const FILLER_WORDS: &[&str] = &["the", "my", "a"];
const MIN_FUZZY_LEN: usize = 4;

/// Where a name leads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Destination {
    /// An `http` or `https` address.
    Url(String),
    /// An app, by the spoken or installed name the host launches.
    App(String),
    /// A file or folder path on this computer.
    Path(String),
}

/// Why a destination was not saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationError(pub String);

impl std::fmt::Display for DestinationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DestinationError {}

impl Destination {
    fn validate(&self) -> Result<(), DestinationError> {
        let (value, what) = match self {
            Destination::Url(value) => (value, "address"),
            Destination::App(value) => (value, "app name"),
            Destination::Path(value) => (value, "path"),
        };
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return Err(DestinationError(format!(
                "the {what} is empty or has control characters"
            )));
        }
        if let Destination::Url(url) = self {
            let lower = url.to_ascii_lowercase();
            let web = lower.starts_with("https://") || lower.starts_with("http://");
            if !web || url.chars().any(char::is_whitespace) {
                return Err(DestinationError(
                    "only http and https addresses are saved".into(),
                ));
            }
        }
        Ok(())
    }
}

/// One saved name, its other names, and where it leads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub destination: Destination,
}

/// The saved destinations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DestinationRegistry {
    #[serde(default)]
    entries: Vec<Entry>,
}

/// Lowercase, no punctuation, no leading "the", "my" or "a".
pub fn normalize_name(text: &str) -> String {
    let mut spoken = words(text);
    while spoken
        .first()
        .is_some_and(|word| FILLER_WORDS.contains(&word.as_str()))
    {
        spoken.remove(0);
    }
    spoken.join(" ")
}

fn fuzzy_budget(len: usize) -> usize {
    if len < MIN_FUZZY_LEN {
        0
    } else {
        len / 5 + 1
    }
}

impl DestinationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Save `name` (replacing an entry of the same normalised name). Aliases are normalised too.
    pub fn save(
        &mut self,
        name: &str,
        aliases: &[&str],
        destination: Destination,
    ) -> Result<(), DestinationError> {
        destination.validate()?;
        let name = normalize_name(name);
        if name.is_empty() {
            return Err(DestinationError("a destination needs a name".into()));
        }
        let aliases: Vec<String> = aliases
            .iter()
            .map(|alias| normalize_name(alias))
            .filter(|alias| !alias.is_empty() && *alias != name)
            .collect();
        match self.entries.iter_mut().find(|entry| entry.name == name) {
            Some(entry) => {
                entry.aliases = aliases;
                entry.destination = destination;
            }
            None => self.entries.push(Entry {
                name,
                aliases,
                destination,
            }),
        }
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let name = normalize_name(name);
        let before = self.entries.len();
        self.entries.retain(|entry| entry.name != name);
        self.entries.len() != before
    }

    /// The entry a spoken name means: exact name or alias, else the one clearly nearest within the
    /// fuzzy budget. Two equally near entries match nothing.
    pub fn find(&self, spoken: &str) -> Option<&Entry> {
        let spoken = normalize_name(spoken);
        if spoken.is_empty() {
            return None;
        }
        if let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.name == spoken || entry.aliases.contains(&spoken))
        {
            return Some(entry);
        }
        let budget = fuzzy_budget(spoken.chars().count());
        if budget == 0 {
            return None;
        }
        let mut best: Option<(&Entry, usize)> = None;
        let mut tied = false;
        for entry in &self.entries {
            let distance = std::iter::once(&entry.name)
                .chain(entry.aliases.iter())
                .map(|candidate| edit_distance(&spoken, candidate))
                .min()
                .unwrap_or(usize::MAX);
            if distance > budget {
                continue;
            }
            match best {
                Some((_, current)) if distance > current => {}
                Some((_, current)) if distance == current => tied = true,
                _ => {
                    best = Some((entry, distance));
                    tied = false;
                }
            }
        }
        if tied {
            return None;
        }
        best.map(|(entry, _)| entry)
    }

    /// Every name and alias, for the recogniser's vocabulary.
    pub fn vocabulary(&self) -> Vec<String> {
        self.entries
            .iter()
            .flat_map(|entry| {
                std::iter::once(entry.name.clone()).chain(entry.aliases.iter().cloned())
            })
            .collect()
    }
}

/// One step of a chain: a [`Step`] the compound grammar already knows, or a destination step.
/// Destination names are as spoken; they resolve when the step runs.
#[derive(Debug, Clone)]
pub enum ChainStep {
    Base(Step),
    /// "go to X", "open X": a saved destination.
    Open(String),
    /// "open X in Y": `app` is a saved name or an app name.
    OpenIn {
        target: String,
        app: String,
    },
    /// "play X".
    Play(String),
}

/// What a chain needs from the host beyond [`CompoundHost`].
pub trait DestinationHost: CompoundHost {
    fn open(&mut self, destination: &Destination) -> Result<(), String>;
    fn open_in(&mut self, destination: &Destination, app: &Destination) -> Result<(), String>;
    fn play(&mut self, destination: &Destination) -> Result<(), String>;
    /// Ask where `name` leads. `None` means no answer was given; the chain stops there. An answer
    /// is saved and the name is not asked again.
    fn ask(&mut self, name: &str) -> Option<Destination>;
}

fn strip_verb<'a>(spoken: &'a [String], verbs: &[&[&str]]) -> Option<&'a [String]> {
    let verb = verbs.iter().find(|verb| {
        spoken.len() > verb.len() && spoken.iter().zip(verb.iter()).all(|(w, v)| w == v)
    })?;
    Some(&spoken[verb.len()..])
}

fn classify_chain(part: &str, registry: &DestinationRegistry, chained: bool) -> Option<ChainStep> {
    let spoken = words(part);
    if let Some(rest) = strip_verb(&spoken, &[&["play"]]) {
        let name = normalize_name(&rest.join(" "));
        return (!name.is_empty()).then_some(ChainStep::Play(name));
    }
    if let Some(rest) = strip_verb(&spoken, &[&["open"]]) {
        if let Some(at) = rest.iter().rposition(|word| word == "in") {
            let target = normalize_name(&rest[..at].join(" "));
            let app = normalize_name(&rest[at + 1..].join(" "));
            if !target.is_empty() && !app.is_empty() {
                return Some(ChainStep::OpenIn { target, app });
            }
        }
    }
    if let Some(rest) = strip_verb(&spoken, OPEN_VERBS) {
        let name = normalize_name(&rest.join(" "));
        if !name.is_empty() && registry.find(&name).is_some() {
            return Some(ChainStep::Open(name));
        }
    }
    if let Some(step) = classify(part) {
        return Some(ChainStep::Base(step));
    }
    if chained {
        if let Some(rest) = strip_verb(&spoken, &[&["go", "to"], &["navigate", "to"], &["visit"]]) {
            let name = normalize_name(&rest.join(" "));
            if !name.is_empty() {
                return Some(ChainStep::Open(name));
            }
        }
    }
    None
}

/// The steps of a spoken chain, or `None` when it is one catalog command, has more than
/// [`MAX_CHAIN_STEPS`] parts, or some part is not understood. A name that is not saved is accepted
/// only inside a chain of two or more parts: a lone "play X" or "open X in Y" needs a saved name, so
/// ordinary dictation is never taken for a destination.
pub fn plan_chain(transcript: &str, registry: &DestinationRegistry) -> Option<Vec<ChainStep>> {
    if recognize_command(transcript).is_some() {
        return None;
    }
    let parts = split_parts(transcript);
    if parts.is_empty() || parts.len() > MAX_CHAIN_STEPS {
        return None;
    }
    let chained = parts.len() > 1;
    let steps: Vec<ChainStep> = parts
        .iter()
        .map(|part| classify_chain(part, registry, chained))
        .collect::<Option<Vec<_>>>()?;
    let is_plan = chained
        || match steps.as_slice() {
            [ChainStep::Open(name) | ChainStep::Play(name)] => registry.find(name).is_some(),
            [ChainStep::OpenIn { target, .. }] => registry.find(target).is_some(),
            [ChainStep::Base(Step::Select(_))] => true,
            _ => false,
        };
    is_plan.then_some(steps)
}

fn resolve<H: DestinationHost>(
    host: &mut H,
    registry: &mut DestinationRegistry,
    asked: &mut Vec<String>,
    name: &str,
) -> Result<Destination, String> {
    if let Some(entry) = registry.find(name) {
        return Ok(entry.destination.clone());
    }
    if asked.iter().any(|seen| seen == name) {
        return Err(format!("no destination named {name}"));
    }
    asked.push(name.to_string());
    let answer = host
        .ask(name)
        .ok_or_else(|| format!("no destination named {name}"))?;
    registry
        .save(name, &[], answer.clone())
        .map_err(|error| error.0)?;
    Ok(answer)
}

fn resolve_app<H: DestinationHost>(
    host: &mut H,
    registry: &mut DestinationRegistry,
    asked: &mut Vec<String>,
    name: &str,
) -> Result<Destination, String> {
    if registry.find(name).is_some() {
        return resolve(host, registry, asked, name);
    }
    Ok(Destination::App(name.to_string()))
}

/// Run a chain in order against the host and the registry. A name not in the registry is asked for
/// once through [`DestinationHost::ask`] and saved. The first step that cannot proceed stops the
/// chain; steps that already ran are not undone.
pub fn run_chain<H: DestinationHost>(
    host: &mut H,
    registry: &mut DestinationRegistry,
    steps: &[ChainStep],
) -> CompoundOutcome {
    let mut asked: Vec<String> = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let result = match step {
            ChainStep::Base(base) => match run_plan(host, std::slice::from_ref(base)) {
                CompoundOutcome::Stopped { reason, .. } => Err(reason),
                CompoundOutcome::Done { .. } => Ok(()),
            },
            ChainStep::Open(name) => resolve(host, registry, &mut asked, name)
                .and_then(|destination| host.open(&destination)),
            ChainStep::Play(name) => resolve(host, registry, &mut asked, name)
                .and_then(|destination| host.play(&destination)),
            ChainStep::OpenIn { target, app } => resolve(host, registry, &mut asked, target)
                .and_then(|destination| {
                    let app = resolve_app(host, registry, &mut asked, app)?;
                    host.open_in(&destination, &app)
                }),
        };
        if let Err(reason) = result {
            return CompoundOutcome::Stopped {
                step: index,
                ran: index,
                reason,
            };
        }
    }
    CompoundOutcome::Done { steps: steps.len() }
}
