//! Per-model settings with a stated origin for every value (#2309).
//!
//! [`resolve`] layers, lowest first: the universal safe default, a provider-family default,
//! the model's profile, a measured override and the user's or session's explicit choice.
//! A documented context window or output limit and the app's [`ProfileLimits`] cap whatever
//! the layers say.
//!
//! Lookups never guess: a profile matches an exact id on an exact [`Route`], and a value no
//! layer states stays `None`. The bundled profiles hold only what a cited source states.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const BUNDLED: &str = include_str!("../assets/model-profiles.json");

/// Window assumed for a model nothing is known about.
pub const DEFAULT_CONTEXT_WINDOW: u64 = 32_768;
/// Share of the context window at which compaction starts, as in the model catalogue.
pub const DEFAULT_COMPACTION_PERCENT: u8 = 70;
/// Requests in flight per model until a limit is stated.
pub const DEFAULT_CONCURRENCY: u32 = 1;

/// How a model is reached. The same model can have different limits on each route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    DirectApi,
    /// Delegated to an installed command-line assistant.
    CliDelegation,
}

/// What a resolved value rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    Defaulted,
    Documented,
    Measured,
    /// The user or the session asked for it.
    Chosen,
}

/// A value, its basis and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profiled<T> {
    pub value: T,
    pub basis: Basis,
    pub source: String,
}

/// One layer of settings; `None` leaves the value to the layers below.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProfileSettings {
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    /// Reasoning effort levels the model accepts.
    pub effort_levels: Option<Vec<String>>,
    pub effort: Option<String>,
    pub tool_calling: Option<bool>,
    pub parallel_tool_calls: Option<bool>,
    pub structured_output: Option<bool>,
    pub prompt_caching: Option<bool>,
    pub native_compaction: Option<bool>,
    pub compaction_percent: Option<u8>,
    pub tool_output_retention_tokens: Option<u64>,
    pub tool_surface: Option<String>,
    pub concurrency: Option<u32>,
}

/// A model's documented settings on one route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelProfile {
    pub id: String,
    pub route: Route,
    pub source: String,
    /// Day `source` was read, `YYYY-MM-DD`.
    pub checked_on: String,
    pub settings: ProfileSettings,
}

/// The app's own safety limits. No layer raises a value above them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProfileLimits {
    pub max_context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub max_concurrency: Option<u32>,
}

/// What to resolve.
#[derive(Debug, Clone, Copy)]
pub struct ProfileRequest<'a> {
    pub id: &'a str,
    pub route: Route,
    pub family: Option<&'a ProfileSettings>,
    pub measured: Option<&'a ProfileSettings>,
    pub choice: Option<&'a ProfileSettings>,
    pub limits: ProfileLimits,
}

impl<'a> ProfileRequest<'a> {
    pub fn new(id: &'a str, route: Route) -> Self {
        Self {
            id,
            route,
            family: None,
            measured: None,
            choice: None,
            limits: ProfileLimits::default(),
        }
    }
}

/// The settings to run a model with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProfile {
    pub id: String,
    pub route: Route,
    /// Whether a model profile exists for this id and route.
    pub has_model_profile: bool,
    pub context_window: Profiled<u64>,
    /// `None`: send no limit and let the provider apply its own.
    pub max_output_tokens: Option<Profiled<u64>>,
    pub effort_levels: Option<Profiled<Vec<String>>>,
    /// `None`: send no effort.
    pub effort: Option<Profiled<String>>,
    pub tool_calling: Option<Profiled<bool>>,
    pub parallel_tool_calls: Option<Profiled<bool>>,
    pub structured_output: Option<Profiled<bool>>,
    pub prompt_caching: Option<Profiled<bool>>,
    pub native_compaction: Option<Profiled<bool>>,
    /// Prompt size at which to compact, derived from the context window.
    pub compaction_threshold_tokens: u64,
    pub tool_output_retention_tokens: Option<Profiled<u64>>,
    pub tool_surface: Option<Profiled<String>>,
    pub concurrency: Profiled<u32>,
}

impl ResolvedProfile {
    /// The line to show or log when the model has no profile.
    pub fn notice(&self) -> Option<String> {
        (!self.has_model_profile).then(|| {
            format!(
                "no model profile for `{}` on this route; using safe defaults",
                self.id
            )
        })
    }
}

/// The profiles bundled with this crate.
pub fn bundled() -> &'static [ModelProfile] {
    #[derive(Deserialize)]
    struct File {
        profiles: Vec<ModelProfile>,
    }
    static PROFILES: OnceLock<Vec<ModelProfile>> = OnceLock::new();
    PROFILES.get_or_init(|| {
        serde_json::from_str::<File>(BUNDLED)
            .expect("bundled model-profiles.json is valid")
            .profiles
    })
}

/// Resolve `request` against the [`bundled`] profiles.
pub fn resolve(request: &ProfileRequest<'_>) -> ResolvedProfile {
    resolve_with(bundled(), request)
}

/// [`resolve`] against the host's own profiles.
pub fn resolve_with(profiles: &[ModelProfile], request: &ProfileRequest<'_>) -> ResolvedProfile {
    let model = profiles
        .iter()
        .find(|p| p.id == request.id && p.route == request.route);
    let layers: Vec<(&ProfileSettings, Basis, &str)> = [
        request
            .family
            .map(|s| (s, Basis::Defaulted, "provider-family default")),
        model.map(|p| (&p.settings, Basis::Documented, p.source.as_str())),
        request
            .measured
            .map(|s| (s, Basis::Measured, "measured override")),
        request
            .choice
            .map(|s| (s, Basis::Chosen, "explicit choice")),
    ]
    .into_iter()
    .flatten()
    .collect();

    let hard = model.map(|p| &p.settings);
    let limits = request.limits;
    let documented = model.map(|p| p.source.as_str());

    let context_window = cap(
        pick(&layers, |s| s.context_window).unwrap_or_else(|| defaulted(DEFAULT_CONTEXT_WINDOW)),
        hard.and_then(|s| s.context_window).zip(documented),
        limits.max_context_window,
    );
    let max_output_tokens = pick(&layers, |s| s.max_output_tokens).map(|v| {
        cap(
            v,
            hard.and_then(|s| s.max_output_tokens).zip(documented),
            limits.max_output_tokens,
        )
    });
    let max_output_tokens = max_output_tokens.or_else(|| limits.max_output_tokens.map(defaulted));
    let effort_levels = hard
        .and_then(|s| s.effort_levels.clone())
        .zip(model)
        .map(|(value, p)| Profiled {
            value,
            basis: Basis::Documented,
            source: p.source.clone(),
        })
        .or_else(|| pick(&layers, |s| s.effort_levels.clone()));
    // An effort the model does not accept is dropped in favour of the next layer down.
    let effort = layers.iter().rev().find_map(|(s, basis, source)| {
        let value = s.effort.clone()?;
        let accepted = effort_levels
            .as_ref()
            .is_none_or(|levels| levels.value.contains(&value));
        accepted.then(|| Profiled {
            value,
            basis: *basis,
            source: (*source).to_owned(),
        })
    });
    let percent = pick(&layers, |s| s.compaction_percent)
        .map_or(DEFAULT_COMPACTION_PERCENT, |p| p.value.clamp(1, 100));
    let compaction_threshold_tokens = context_window.value.saturating_mul(u64::from(percent)) / 100;
    let concurrency = cap(
        pick(&layers, |s| s.concurrency).unwrap_or_else(|| defaulted(DEFAULT_CONCURRENCY)),
        None,
        limits.max_concurrency,
    );

    ResolvedProfile {
        id: request.id.to_owned(),
        route: request.route,
        has_model_profile: model.is_some(),
        compaction_threshold_tokens,
        context_window,
        max_output_tokens,
        effort_levels,
        effort,
        tool_calling: pick(&layers, |s| s.tool_calling),
        parallel_tool_calls: pick(&layers, |s| s.parallel_tool_calls),
        structured_output: pick(&layers, |s| s.structured_output),
        prompt_caching: pick(&layers, |s| s.prompt_caching),
        native_compaction: pick(&layers, |s| s.native_compaction),
        tool_output_retention_tokens: pick(&layers, |s| s.tool_output_retention_tokens),
        tool_surface: pick(&layers, |s| s.tool_surface.clone()),
        concurrency,
    }
}

fn pick<T>(
    layers: &[(&ProfileSettings, Basis, &str)],
    get: impl Fn(&ProfileSettings) -> Option<T>,
) -> Option<Profiled<T>> {
    layers.iter().rev().find_map(|(s, basis, source)| {
        get(s).map(|value| Profiled {
            value,
            basis: *basis,
            source: (*source).to_owned(),
        })
    })
}

fn defaulted<T>(value: T) -> Profiled<T> {
    Profiled {
        value,
        basis: Basis::Defaulted,
        source: "safe default".to_owned(),
    }
}

/// A lowered value takes the basis and source of the ceiling that set it.
fn cap<T: Ord + Copy>(
    mut v: Profiled<T>,
    documented: Option<(T, &str)>,
    app_limit: Option<T>,
) -> Profiled<T> {
    let documented = documented.map(|(max, source)| (max, Basis::Documented, source));
    let app_limit = app_limit.map(|max| (max, Basis::Defaulted, "app limit"));
    for (max, basis, source) in [documented, app_limit].into_iter().flatten() {
        if v.value > max {
            v = Profiled {
                value: max,
                basis,
                source: source.to_owned(),
            };
        }
    }
    v
}
