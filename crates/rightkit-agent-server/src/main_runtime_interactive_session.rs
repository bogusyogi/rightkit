// Bare-invocation interactive session (par #222).
//
// `{app}` with no subcommand used to be a clap usage error. This module
// gives it the same shape as bare `claude`/`codex`/`hermes`: submit a prompt
// to the engine via the same `run_session` path `{app} run` uses (so
// provider/workspace/API-key resolution is identical), stream the response,
// loop. `/quit`, Ctrl-D on an empty line, or EOF exits cleanly.
//
// R6/CR-20: when stdin/stdout are a real terminal, `run()` now hands off to
// `crate::tui_host::drive` — the real event-loop/composer/scheduler host
// built for this lane, implementing `TurnHost` below via `EngineTurnHost`.
// The original line-oriented `run_loop`/`classify_line` stay in place as the
// fallback for a non-tty stdin (a pipe, CI), where raw mode is not an option
// at all, and remain covered by the tests at the bottom of this file.
//
// Included (not `mod`-declared with `use`) from `main_runtime.rs` so it
// shares that file's flat scope — `RunArgs`, `run_session`, and
// `InputFormat` below refer to the ones defined in the sibling
// `main_runtime_run_*.rs` files via the same `include!` mechanism the rest
// of this binary uses.
use super::*;

#[path = "main_runtime_interactive_session/interactive_session.rs"]
pub(super) mod interactive_session;
