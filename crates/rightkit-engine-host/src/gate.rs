//! The command gate in front of a method table: the read-only second engine, the dry-run refusal,
//! methods served only to an owner surface or to a named caller, unknown methods, and which table
//! rows are long. The host names itself, its owner surfaces and its method lists.
use rightkit_job_queue::{JobError, JobResult};
use std::collections::HashSet;

/// Who refuses: the host's name, the surfaces its owner-only methods are served to (as the refusal
/// words them), and whether this engine is the read-only one.
#[derive(Clone, Copy, Debug)]
pub struct Gate<'a> {
    pub app: &'a str,
    pub owner_surfaces: &'a str,
    pub read_only: bool,
}

/// Method lists a bare call (no caller label, no origin) is refused for, in this order.
#[derive(Clone, Copy, Debug)]
pub struct Gated<'a> {
    /// `owner_ui_required`.
    pub owner_only: &'a [&'a str],
    /// `origin_required`: served only with the caller's label.
    pub needs_label: &'a [&'a str],
    /// `origin_required`: served only with the caller's origin.
    pub needs_origin: &'a [&'a str],
}

impl Gate<'_> {
    /// `read_only` when another engine owns this computer.
    pub fn owned(&self, method: &str) -> JobResult<()> {
        if !self.read_only {
            return Ok(());
        }
        Err(JobError::new(
            "read_only",
            format!(
                "another {} engine owns this computer; {method} runs only there",
                self.app
            ),
        ))
    }

    /// [`Gate::owned`], except for the methods in `safe`.
    pub fn owned_unless(&self, safe: &[&str], method: &str) -> JobResult<()> {
        if safe.contains(&method) {
            return Ok(());
        }
        self.owned(method)
    }

    /// A method that changes things: [`Gate::owned`], then [`no_preview`].
    pub fn changes(&self, method: &str, dry_run: bool) -> JobResult<()> {
        self.owned(method)?;
        no_preview(method, dry_run)
    }

    /// The refusal of an owner-surface method.
    pub fn owner_ui_required(&self, method: &str) -> JobError {
        JobError::new(
            "owner_ui_required",
            format!(
                "{method} is served only to {} on the resident engine",
                self.owner_surfaces
            ),
        )
    }

    /// Refuses a bare call of a method that needs to know who calls.
    pub fn bare(&self, classes: &Gated<'_>, method: &str) -> JobResult<()> {
        if classes.owner_only.contains(&method) {
            return Err(self.owner_ui_required(method));
        }
        let needs = if classes.needs_label.contains(&method) {
            "label"
        } else if classes.needs_origin.contains(&method) {
            "origin"
        } else {
            return Ok(());
        };
        Err(JobError::new(
            "origin_required",
            format!("{method} is served only with the caller's {needs} on the resident engine"),
        ))
    }
}

/// `dry_run_unsupported` when `dry_run` is asked for.
pub fn no_preview(method: &str, dry_run: bool) -> JobResult<()> {
    if !dry_run {
        return Ok(());
    }
    Err(JobError::new(
        "dry_run_unsupported",
        format!("{method} cannot be previewed with dry_run"),
    ))
}

/// The `unknown_method` refusal.
pub fn unknown_method(method: &str) -> JobError {
    JobError::new("unknown_method", format!("unknown method: {method}"))
}

/// `unknown_method` unless `served` names `method`.
pub fn known(served: &[&str], method: &str) -> JobResult<()> {
    if served.contains(&method) {
        Ok(())
    } else {
        Err(unknown_method(method))
    }
}

/// One row of a host's method table.
pub struct Command<H> {
    pub name: &'static str,
    pub long: bool,
    pub run: H,
}

/// The row that serves `method`.
pub fn find<'t, H>(table: &'t [Command<H>], method: &str) -> Option<&'t Command<H>> {
    table.iter().find(|command| command.name == method)
}

/// Whether `method` is in `also_long` or is a long row of `table`.
pub fn is_long<H>(table: &[Command<H>], method: &str, also_long: &[&str]) -> bool {
    also_long.contains(&method) || find(table, method).is_some_and(|command| command.long)
}

/// The methods of the shared video engine commands that may run long: a host serves each on its own
/// thread, so cancels and status calls stay live.
pub const VIDEO_LONG_METHODS: &[&str] = &[
    "render",
    "generate",
    "assemble",
    "mic.align",
    "motion.score",
    "motion.storyboard",
    "audio.reverb_throw",
    "brief.run",
    "colour.scopes",
    "batch.run",
    "bundle.export",
    "bundle.import",
    "broll.cover_silence",
    "transcribe",
    "autoedit.apply",
    "shorts.accept",
    "qa.run",
    "package.build",
    "source.verify",
    "reframe.analyze",
    "reframe.analyze_missing",
    "reframe.render",
    "recipe.run",
    "clip.export",
    "models.install",
];

/// The params that name the target of each shared video cancel method, most preferred first, for
/// its dry run; `None` for a method that cancels nothing.
pub fn video_cancel_keys(method: &str) -> Option<&'static [&'static str]> {
    match method {
        "genright.cancel" => Some(&["request_id"]),
        "assemble.cancel" => Some(&["job", "assemble_id"]),
        "render.cancel" | "transcribe.cancel" | "recipe.cancel" => Some(&["job"]),
        _ => None,
    }
}

/// The capabilities a method list adds to a doctor report: every method except a `*.cancel`, at
/// version 1.
pub fn method_capabilities<'a>(
    methods: impl IntoIterator<Item = &'a &'a str>,
) -> Vec<(String, u32)> {
    methods
        .into_iter()
        .filter(|method| !method.ends_with(".cancel"))
        .map(|method| (method.to_string(), 1))
        .collect()
}

/// The names of the table's rows that are not long.
pub fn quick_names<H>(table: &[Command<H>]) -> HashSet<&'static str> {
    table
        .iter()
        .filter(|command| !command.long)
        .map(|command| command.name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GATE: Gate<'static> = Gate {
        app: "Demo",
        owner_surfaces: "the panel",
        read_only: true,
    };

    #[test]
    fn a_read_only_engine_serves_only_the_safe_methods() {
        assert!(GATE.owned_unless(&["a.read"], "a.read").is_ok());
        let refused = GATE.owned_unless(&["a.read"], "a.write").unwrap_err();
        assert_eq!(refused.code, "read_only");
    }

    #[test]
    fn a_cancel_is_never_long_and_never_a_capability() {
        for cancel in [
            "genright.cancel",
            "assemble.cancel",
            "render.cancel",
            "transcribe.cancel",
            "recipe.cancel",
        ] {
            assert!(video_cancel_keys(cancel).is_some());
            assert!(!VIDEO_LONG_METHODS.contains(&cancel));
            assert!(method_capabilities(&[cancel]).is_empty());
        }
        assert_eq!(video_cancel_keys("render"), None);
        assert_eq!(
            method_capabilities(&["render", "render.cancel"]),
            [("render".to_string(), 1)]
        );
    }

    #[test]
    fn a_bare_call_is_refused_by_class() {
        let classes = Gated {
            owner_only: &["o"],
            needs_label: &["l"],
            needs_origin: &["r"],
        };
        assert_eq!(
            GATE.bare(&classes, "o").unwrap_err().code,
            "owner_ui_required"
        );
        assert_eq!(
            GATE.bare(&classes, "l").unwrap_err().code,
            "origin_required"
        );
        assert_eq!(
            GATE.bare(&classes, "r").unwrap_err().code,
            "origin_required"
        );
        assert!(GATE.bare(&classes, "other").is_ok());
    }
}
