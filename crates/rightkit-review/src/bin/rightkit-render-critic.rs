//! Out-of-process deterministic critic: `rightkit_review::render_qa::critic::run_stdio`.

use std::process::ExitCode;

use rightkit_review::render_qa::critic::run_stdio;

fn main() -> ExitCode {
    run_stdio("rightkit-render-critic")
}
