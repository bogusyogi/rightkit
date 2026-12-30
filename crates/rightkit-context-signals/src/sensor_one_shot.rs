use std::path::Path;
use std::time::Duration;

use rightkit_repo_graph::one_shot_check::{one_shot_plan, tier_allowed_one_shot, OneShotPlan};
use rightkit_repo_graph::sensor_adapters::{
    adapter_for, result_is_complete, CompletionSignal, SensorTool, ToolAuthority,
};
use rightkit_repo_graph::sensor_key::{SensorLanguage, SensorTier};
use rightkit_sandbox::{ResourceAuthority, ResourceProfile, Sandbox, SandboxCommand};

use crate::sensor_compile_control::{analyser_policy, AnalyserSpec, CompilerSet};
use crate::sensor_program::tool_program;

pub const ONE_SHOT_TOOL_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OneShotToolResult {
    pub tool: &'static str,
    pub tier: SensorTier,
    pub complete: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OneShotReport {
    pub label: &'static str,
    pub tiers: Vec<SensorTier>,
    pub results: Vec<OneShotToolResult>,
    pub skipped_live_tiers: Vec<SensorTier>,
}

pub fn run_one_shot(
    root: &Path,
    language: SensorLanguage,
    file: &Path,
    compilers: &CompilerSet,
) -> OneShotReport {
    let plan: OneShotPlan = one_shot_plan(false);
    let adapter = adapter_for(language);
    let sandbox = Sandbox::new(ResourceAuthority::new(ResourceProfile::Practical));
    let mut results = Vec::new();
    for tool in adapter.configured_tools(root) {
        if !tier_allowed_one_shot(tool.tier) || tool.authority != ToolAuthority::Pure {
            continue;
        }
        results.push(run_tool(&sandbox, root, tool, file, compilers));
    }
    OneShotReport {
        label: plan.label,
        tiers: plan.tiers,
        results,
        skipped_live_tiers: vec![
            SensorTier::LiveSemantic,
            SensorTier::Targeted,
            SensorTier::Full,
        ],
    }
}

pub fn run_tool(
    sandbox: &Sandbox,
    root: &Path,
    tool: &'static SensorTool,
    file: &Path,
    compilers: &CompilerSet,
) -> OneShotToolResult {
    let found = match tool_program(tool.program) {
        Ok(found) => found,
        Err(refused) => {
            stderr_line!("[sensor] {refused}");
            return OneShotToolResult {
                tool: tool.name,
                tier: tool.tier,
                complete: false,
                exit_code: None,
                stdout: String::new(),
            };
        }
    };
    let spec = AnalyserSpec {
        program: found.program,
        args: found
            .leading_args
            .into_iter()
            .chain(tool.args.iter().map(|arg| (*arg).into()))
            .chain([file.as_os_str().to_owned()])
            .collect(),
        cwd: root.to_path_buf(),
        helpers: Vec::new(),
        rustright_client: None,
        read_roots: std::iter::once(root.to_path_buf())
            .chain(found.read_roots)
            .collect(),
        write_roots: Vec::new(),
        env: Vec::new(),
    };
    let policy = analyser_policy(&spec, compilers);
    let command = SandboxCommand::new(spec.program.clone())
        .args(spec.args.clone())
        .cwd(root);
    let output = sandbox
        .spawn(&policy, command)
        .map_err(std::io::Error::other)
        .and_then(|child| child.wait_with_output(ONE_SHOT_TOOL_TIMEOUT));
    match output {
        Ok(output) => {
            let exit_code = output.status.and_then(|status| status.code());
            let signal = CompletionSignal {
                exit_code,
                timed_out: output.timed_out,
                ..CompletionSignal::default()
            };
            OneShotToolResult {
                tool: tool.name,
                tier: tool.tier,
                complete: result_is_complete(tool.completion, &signal),
                exit_code,
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            }
        }
        Err(_) => OneShotToolResult {
            tool: tool.name,
            tier: tool.tier,
            complete: false,
            exit_code: None,
            stdout: String::new(),
        },
    }
}
