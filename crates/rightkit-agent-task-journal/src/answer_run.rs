//! A question answered with every tool off, over the owner's primary and fallback model routes (feature `cli-run`):
//! Claude Code or Codex, each found, stripped of its tools and run once in a scratch folder. The product is behind
//! [`AnswerHost`]: its words, setting keys, folders and switches.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Instant;

use rightkit_agent_task_contract::act_params::quote_of;
use serde_json::{Map, Value};

use crate::agent_cli::{self, CliSpec, CliWords, RunAnswer, Unresolved};
use crate::routes::{self, Route, NOT_INSTALLED_CODE, NOT_SIGNED_IN_CODE};
use crate::{parse_request_params, request_result, RunCtl, TaskError, TaskInput};

/// The host's names and words for these runs.
pub struct AnswerRules {
    pub claude: Route,
    pub codex: Route,
    pub primary_key: &'static str,
    pub fallback_key: &'static str,
    pub claude_path_key: &'static str,
    pub cli: &'static CliWords,
    /// The preset of Claude Code no longer turns every tool off.
    pub tools_not_off: &'static str,
    pub settings_unreadable: &'static str,
    pub claude_path_not_executable: &'static str,
    pub claude_not_found: &'static str,
    pub codex_not_found: &'static str,
    pub preamble: &'static str,
    /// The preamble of an answer that is read aloud.
    pub speech_preamble: &'static str,
}

/// Where this computer keeps programs.
pub struct Places {
    pub home: PathBuf,
    pub appdata: Option<OsString>,
    pub search_path: Option<OsString>,
}

pub trait AnswerHost {
    fn rules(&self) -> &'static AnswerRules;
    /// The host's own copy of the settings an agent may not change; `None` when it cannot be read.
    fn protected_settings(&self) -> Option<Map<String, Value>>;
    fn places(&self) -> Places;
    fn scratch_root(&self) -> PathBuf;
    /// Hears how removing a run's scratch folder went.
    fn scratch_removed(&self) -> fn(std::io::Result<()>);
    fn require_switch(&self) -> Result<(), TaskError>;
    fn require_not_stopped(&self) -> Result<(), TaskError>;
    /// The attempts of a run were not recorded.
    fn attempts_unrecorded(&self);
}

/// The Claude Code program. Nothing is found while the settings cannot be read: the path they may name cannot be trusted.
pub fn claude_program(host: &dyn AnswerHost) -> Result<PathBuf, TaskError> {
    let rules = host.rules();
    let not_installed = |what: &str| TaskError::new(NOT_INSTALLED_CODE, what);
    let Some(settings) = host.protected_settings() else {
        return Err(not_installed(rules.settings_unreadable));
    };
    let places = host.places();
    agent_cli::resolve_claude(
        settings.get(rules.claude_path_key).and_then(Value::as_str),
        &places.home,
        places.appdata.as_deref(),
        places.search_path.as_deref(),
    )
    .map_err(|why| {
        not_installed(match why {
            Unresolved::ConfiguredNotExecutable => rules.claude_path_not_executable,
            Unresolved::NotFound => rules.claude_not_found,
        })
    })
}

/// One answer of Claude Code. An empty `model` is its default.
pub fn ask_claude(
    host: &dyn AnswerHost,
    system: &str,
    prompt: &str,
    model: &str,
) -> Result<RunAnswer, TaskError> {
    host.require_not_stopped()?;
    let spec = agent_cli::answer_only_spec(claude_program(host)?)
        .ok_or_else(|| TaskError::new("agent_failed", host.rules().tools_not_off))?;
    run_spec(host, spec, system, prompt, model)
}

/// One answer of Codex, in the words of [`AnswerRules::cli`] with its name in place of Claude Code's.
pub fn ask_codex(
    host: &dyn AnswerHost,
    system: &str,
    prompt: &str,
) -> Result<RunAnswer, TaskError> {
    host.require_not_stopped()?;
    let places = host.places();
    let program = agent_cli::resolve_codex(
        &places.home,
        places.appdata.as_deref(),
        places.search_path.as_deref(),
    )
    .ok_or_else(|| TaskError::new(NOT_INSTALLED_CODE, host.rules().codex_not_found))?;
    let spec = agent_cli::codex_no_tools_spec(program);
    run_spec(host, spec, system, prompt, "")
        .map_err(|error| TaskError::new(&error.code, error.message.replace("Claude Code", "Codex")))
}

fn run_spec(
    host: &dyn AnswerHost,
    spec: CliSpec,
    system: &str,
    prompt: &str,
    model: &str,
) -> Result<RunAnswer, TaskError> {
    agent_cli::run_once(
        spec,
        &host.scratch_root(),
        host.scratch_removed(),
        host.rules().cli,
        system,
        prompt,
        model,
    )
}

/// The primary route (Claude Code unless the settings name another) and the fallback, which may be empty.
fn configured_routes(host: &dyn AnswerHost) -> (String, String) {
    let rules = host.rules();
    let settings = host.protected_settings();
    let read = |key: &str| {
        settings
            .as_ref()
            .and_then(|values| values.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let primary = read(rules.primary_key);
    let primary = if primary.is_empty() {
        rules.claude.id.to_string()
    } else {
        primary
    };
    (primary, read(rules.fallback_key))
}

/// [`routes::over_routes`] over the routes the settings name, the attempts recorded as an event of the run.
pub fn over_routes<T>(
    host: &dyn AnswerHost,
    ctl: &RunCtl<'_>,
    asked: Option<&str>,
    run: impl FnMut(&str) -> Result<T, TaskError>,
) -> Result<(T, Value), TaskError> {
    let rules = host.rules();
    let (primary, fallback) = configured_routes(host);
    routes::over_routes(
        &[rules.claude, rules.codex],
        &primary,
        &fallback,
        asked,
        |event| ctl.tool_event(event),
        || host.attempts_unrecorded(),
        run,
    )
}

/// Runs an accepted question task and returns its result.
pub fn run_request(host: &dyn AnswerHost, input: &TaskInput<'_>) -> Result<Value, TaskError> {
    let started = Instant::now();
    host.require_switch()?;
    let rules = host.rules();
    let params = parse_request_params(input.params, &[rules.claude.id, rules.codex.id])?;
    let Some(quote) = quote_of(&input.envelope.intent.source) else {
        return Err(TaskError::new(
            "unsupported_origin",
            "agent.request needs a quoted request",
        ));
    };
    let model = params.model.as_deref().unwrap_or_default();
    let system = if params.reply.as_deref() == Some("speech") {
        rules.speech_preamble
    } else {
        rules.preamble
    };
    let (done, routing) = over_routes(host, input.ctl, params.route.as_deref(), |route| {
        if route == rules.codex.id {
            ask_codex(host, system, quote)
        } else {
            ask_claude(host, system, quote, model)
        }
    })?;
    Ok(request_result(
        input.kind,
        &routing,
        params.model.as_deref(),
        &done.text,
        done.usage,
        done.cost_usd,
        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    ))
}

/// One answer of Claude Code outside the journal, trimmed; a failure is a code and a message.
pub fn answer_once(
    host: &dyn AnswerHost,
    question: &str,
    max_bytes: usize,
) -> Result<String, (&'static str, String)> {
    let question = question.trim();
    if question.is_empty() || question.len() > max_bytes {
        return Err((
            "invalid_params",
            format!("the question must be 1 to {max_bytes} bytes"),
        ));
    }
    let done = ask_claude(host, host.rules().preamble, question, "").map_err(|e| {
        let code: &'static str = match e.code.as_str() {
            NOT_INSTALLED_CODE | NOT_SIGNED_IN_CODE => "no_provider",
            "agent_timed_out" => "timed_out",
            _ => "agent_failed",
        };
        (code, e.message)
    })?;
    let text = done.text.trim();
    if text.is_empty() {
        return Err((
            "agent_failed",
            "the assistant gave no answer text".to_string(),
        ));
    }
    Ok(text.to_string())
}

/// [`answer_once`] that keeps what it answered: `keep` hears the question and the answer, and
/// `setup` is said instead of the reason when no provider can answer.
pub fn answer_kept(
    host: &dyn AnswerHost,
    question: &str,
    max_bytes: usize,
    setup: &str,
    keep: impl FnOnce(&str, &str),
) -> Result<String, (&'static str, String)> {
    kept(
        answer_once(host, question, max_bytes),
        question,
        setup,
        keep,
    )
}

fn kept(
    answered: Result<String, (&'static str, String)>,
    question: &str,
    setup: &str,
    keep: impl FnOnce(&str, &str),
) -> Result<String, (&'static str, String)> {
    match answered {
        Ok(answer) => {
            keep(question, &answer);
            Ok(answer)
        }
        Err(("no_provider", _)) => Err(("no_provider", setup.to_string())),
        Err(refused) => Err(refused),
    }
}

#[cfg(test)]
mod tests {
    use super::kept;

    #[test]
    fn only_an_answer_is_kept_and_no_provider_says_how_to_set_up() {
        let mut heard = Vec::new();
        let ok = kept(Ok("a".into()), " q ", "set up", |q, a| {
            heard.push((q.to_string(), a.to_string()))
        });
        assert_eq!(ok, Ok("a".to_string()));
        assert_eq!(heard, [(" q ".to_string(), "a".to_string())]);
        let none = kept(
            Err(("no_provider", "why".into())),
            "q",
            "set up",
            |_, _| unreachable!(),
        );
        assert_eq!(none, Err(("no_provider", "set up".to_string())));
        let failed = kept(
            Err(("timed_out", "why".into())),
            "q",
            "set up",
            |_, _| unreachable!(),
        );
        assert_eq!(failed, Err(("timed_out", "why".to_string())));
    }
}
