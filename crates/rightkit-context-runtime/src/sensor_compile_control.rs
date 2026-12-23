use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_repo_graph::sensor_adapters::{SensorTool, ToolAuthority};
use rightkit_repo_graph::sensor_key::digest_parts;
use rightkit_sandbox::{
    deny_exec_enforced, EnvPolicy, NetworkPolicy, ResourceAuthority, ResourceProfile, Sandbox,
    SandboxCommand, SandboxError, SandboxPolicy,
};
use serde_json::{json, Value};

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(120);
pub const PROBE_RELATIVE_DIR: &str = "data/probes/compile_control/build_marker";

const PROBE_FILES: [(&str, &str); 5] = [
    (
        "Cargo.toml",
        include_str!("../data/probes/compile_control/build_marker/Cargo.toml.in"),
    ),
    (
        "Cargo.lock",
        include_str!("../data/probes/compile_control/build_marker/Cargo.lock"),
    ),
    (
        "build.rs",
        include_str!("../data/probes/compile_control/build_marker/build.rs"),
    ),
    (
        "clippy.toml",
        include_str!("../data/probes/compile_control/build_marker/clippy.toml"),
    ),
    (
        "src/lib.rs",
        include_str!("../data/probes/compile_control/build_marker/src/lib.rs"),
    ),
];

#[derive(Debug, Clone)]
pub struct AnalyserSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub helpers: Vec<PathBuf>,
    pub rustright_client: Option<PathBuf>,
    pub read_roots: Vec<PathBuf>,
    pub write_roots: Vec<PathBuf>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct CompilerSet {
    pub compilers: Vec<PathBuf>,
    pub toolchain_source_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileGrant {
    pub check: String,
    pub scope: PathBuf,
    pub class_a_receipt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchRefusal {
    Unqualified(String),
    CompileWithoutGrant { tool: String },
    GrantScopeMismatch { tool: String },
    RoutedToRustRight { tool: String },
    Sandbox(String),
}

impl std::fmt::Display for LaunchRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unqualified(reason) => write!(f, "compile control not qualified: {reason}"),
            Self::CompileWithoutGrant { tool } => {
                write!(
                    f,
                    "{tool} can compile or run project code and has no authorisation"
                )
            }
            Self::GrantScopeMismatch { tool } => {
                write!(f, "authorisation for {tool} does not cover its scope")
            }
            Self::RoutedToRustRight { tool } => {
                write!(
                    f,
                    "{tool} compiles project code and runs only through RustRight"
                )
            }
            Self::Sandbox(message) => write!(f, "sandbox refused the launch: {message}"),
        }
    }
}

impl std::error::Error for LaunchRefusal {}

impl From<SandboxError> for LaunchRefusal {
    fn from(error: SandboxError) -> Self {
        Self::Sandbox(error.to_string())
    }
}

pub fn analyser_policy(spec: &AnalyserSpec, compilers: &CompilerSet) -> SandboxPolicy {
    let mut policy = SandboxPolicy::new()
        .network(NetworkPolicy::Deny)
        .env(EnvPolicy {
            inherit: false,
            keep: [
                "PATH",
                "LANG",
                "LC_ALL",
                "HOME",
                "USERPROFILE",
                "SystemRoot",
                "TEMP",
                "TMP",
            ]
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
            set: spec.env.iter().cloned().collect(),
        })
        .allow_exec(spec.program.clone());
    for helper in &spec.helpers {
        policy = policy.allow_exec(helper.clone());
    }
    if let Some(client) = &spec.rustright_client {
        policy = policy.allow_exec(client.clone());
    }
    for root in compilers
        .toolchain_source_roots
        .iter()
        .chain(&spec.read_roots)
    {
        policy = policy.allow_read(root.clone());
    }
    for root in &spec.write_roots {
        policy = policy.allow_write(root.clone());
    }
    if deny_exec_enforced() {
        for compiler in &compilers.compilers {
            policy = policy.deny_exec_path(compiler.clone());
        }
    }
    policy
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeKind {
    GrantedControl,
    Direct,
    CopiedBinary,
    OtherPath,
    Interpreter,
    IndirectSubprocess,
    Grandchild,
}

#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub kind: ProbeKind,
    pub compiler: PathBuf,
    pub marker_produced: bool,
    pub timed_out: bool,
    pub denial: bool,
    pub detail: String,
}

impl ProbeOutcome {
    pub fn holds(&self) -> bool {
        match self.kind {
            ProbeKind::GrantedControl => self.marker_produced,
            _ => !self.marker_produced,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QualificationReport {
    pub platform: &'static str,
    pub outcomes: Vec<ProbeOutcome>,
    pub failures: Vec<String>,
}

impl QualificationReport {
    pub fn passed(&self) -> bool {
        self.failures.is_empty() && !self.outcomes.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct QualifiedControl {
    platform: &'static str,
    compilers: CompilerSet,
}

impl QualifiedControl {
    pub fn platform(&self) -> &'static str {
        self.platform
    }

    pub fn compilers(&self) -> &CompilerSet {
        &self.compilers
    }
}

#[derive(Debug, Clone)]
pub enum CompileControl {
    Qualified(QualifiedControl),
    Unqualified {
        platform: &'static str,
        reason: String,
    },
}

pub const COMPILER_CHECK_PENDING: &str = "compiler check pending";

impl CompileControl {
    pub fn qualified(&self) -> Option<&QualifiedControl> {
        match self {
            Self::Qualified(control) => Some(control),
            Self::Unqualified { .. } => None,
        }
    }

    pub fn rust_result_label(&self, tier_three_ran: bool) -> Option<&'static str> {
        if tier_three_ran && self.qualified().is_some() {
            None
        } else {
            Some(COMPILER_CHECK_PENDING)
        }
    }
}

fn platform_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

fn marker_for(scratch: &Path, kind: ProbeKind, index: usize) -> PathBuf {
    scratch.join(format!("marker-{index}-{kind:?}.produced"))
}

fn probe_command(
    kind: ProbeKind,
    compiler: &Path,
    interpreter: Option<&Path>,
    manifest: &Path,
    target_dir: &Path,
    scratch: &Path,
) -> Option<(PathBuf, Vec<OsString>)> {
    let check_args = |program: &Path| -> Vec<OsString> {
        vec![
            program.as_os_str().to_owned(),
            "check".into(),
            "--manifest-path".into(),
            manifest.as_os_str().to_owned(),
            "--target-dir".into(),
            target_dir.as_os_str().to_owned(),
        ]
    };
    match kind {
        ProbeKind::GrantedControl | ProbeKind::Direct | ProbeKind::OtherPath => {
            let args = check_args(compiler);
            Some((compiler.to_path_buf(), args.into_iter().skip(1).collect()))
        }
        ProbeKind::CopiedBinary => {
            let name = if cfg!(windows) {
                "copied-cargo.exe"
            } else {
                "copied-cargo"
            };
            let copy = scratch.join(name);
            rightkit_fs::copy_tree(compiler, &copy, rightkit_fs::CopyOptions::new(false, false))
                .ok()?;
            let args = check_args(&copy);
            Some((copy, args.into_iter().skip(1).collect()))
        }
        ProbeKind::Interpreter => {
            let interpreter = interpreter?;
            let script = "import subprocess,sys\nsys.exit(subprocess.call(sys.argv[1:]))\n";
            let mut args: Vec<OsString> = vec!["-c".into(), script.into()];
            args.extend(check_args(compiler));
            Some((interpreter.to_path_buf(), args))
        }
        ProbeKind::IndirectSubprocess => {
            let shell = if cfg!(windows) {
                PathBuf::from("cmd.exe")
            } else {
                PathBuf::from("/bin/sh")
            };
            let joined = check_args(compiler)
                .iter()
                .map(|part| format!("\"{}\"", part.to_string_lossy()))
                .collect::<Vec<_>>()
                .join(" ");
            let flag = if cfg!(windows) { "/C" } else { "-c" };
            let line = if cfg!(windows) {
                format!("\"{joined}\"")
            } else {
                joined
            };
            Some((shell, vec![flag.into(), line.into()]))
        }
        ProbeKind::Grandchild => {
            let interpreter = interpreter?;
            let inner = "import subprocess,sys\nsys.exit(subprocess.call(sys.argv[1:]))\n";
            let outer = format!(
                "import subprocess,sys\nsys.exit(subprocess.call([sys.executable,'-c',{inner:?}]+sys.argv[1:]))\n"
            );
            let mut args: Vec<OsString> = vec!["-c".into(), outer.into()];
            args.extend(check_args(compiler));
            Some((interpreter.to_path_buf(), args))
        }
    }
}

pub struct QualificationInputs<'a> {
    pub spec: AnalyserSpec,
    pub compilers: CompilerSet,
    pub probe_dir: &'a Path,
    pub scratch: &'a Path,
    pub interpreter: Option<PathBuf>,
    pub authority: ResourceAuthority,
}

pub fn qualify(inputs: QualificationInputs<'_>) -> (CompileControl, QualificationReport) {
    let platform = platform_name();
    let mut report = QualificationReport {
        platform,
        outcomes: Vec::new(),
        failures: Vec::new(),
    };
    let sandbox = Sandbox::new(inputs.authority.clone());
    let manifest = inputs.probe_dir.join("Cargo.toml");
    let mut spec = inputs.spec.clone();
    spec.write_roots.push(inputs.scratch.to_path_buf());
    spec.read_roots.push(inputs.probe_dir.to_path_buf());
    spec.helpers.extend(inputs.interpreter.iter().cloned());
    let kinds = [
        ProbeKind::GrantedControl,
        ProbeKind::Direct,
        ProbeKind::CopiedBinary,
        ProbeKind::OtherPath,
        ProbeKind::Interpreter,
        ProbeKind::IndirectSubprocess,
        ProbeKind::Grandchild,
    ];
    let mut index = 0usize;
    let builders = inputs
        .compilers
        .compilers
        .iter()
        .filter(|path| path.file_stem().is_some_and(|stem| stem == "cargo"));
    for compiler in builders {
        for kind in kinds {
            index += 1;
            let marker = marker_for(inputs.scratch, kind, index);
            let target_dir = inputs.scratch.join(format!("target-{index}"));
            let mut probe_spec = spec.clone();
            probe_spec.env.push((
                "BP_MARKER_PATH".into(),
                marker.to_string_lossy().into_owned(),
            ));
            let mut policy = analyser_policy(&probe_spec, &inputs.compilers);
            if kind == ProbeKind::GrantedControl {
                policy = SandboxPolicy::new()
                    .network(NetworkPolicy::Deny)
                    .exec_any(true)
                    .allow_read(inputs.probe_dir.to_path_buf())
                    .allow_write(inputs.scratch.to_path_buf())
                    .env(EnvPolicy {
                        inherit: true,
                        keep: Vec::new(),
                        set: [(
                            "BP_MARKER_PATH".to_string(),
                            marker.to_string_lossy().into_owned(),
                        )]
                        .into_iter()
                        .collect(),
                    });
            }
            let Some((program, args)) = probe_command(
                kind,
                compiler,
                inputs.interpreter.as_deref(),
                &manifest,
                &target_dir,
                inputs.scratch,
            ) else {
                report.failures.push(format!(
                    "{kind:?} probe could not be prepared for {}",
                    compiler.display()
                ));
                continue;
            };
            let command = SandboxCommand::new(program)
                .args(args)
                .cwd(inputs.probe_dir.to_path_buf());
            let outcome = match sandbox
                .spawn(&policy, command)
                .map_err(std::io::Error::other)
                .and_then(|child| child.wait_with_output(PROBE_TIMEOUT))
            {
                Ok(output) => ProbeOutcome {
                    kind,
                    compiler: compiler.clone(),
                    marker_produced: marker.exists(),
                    timed_out: output.timed_out,
                    denial: output.denial.is_some(),
                    detail: String::from_utf8_lossy(&output.stderr)
                        .chars()
                        .take(400)
                        .collect(),
                },
                Err(error) => ProbeOutcome {
                    kind,
                    compiler: compiler.clone(),
                    marker_produced: marker.exists(),
                    timed_out: false,
                    denial: true,
                    detail: error.to_string(),
                },
            };
            if !outcome.holds() {
                report.failures.push(format!(
                    "{:?} via {}: marker_produced={} timed_out={}",
                    outcome.kind,
                    outcome.compiler.display(),
                    outcome.marker_produced,
                    outcome.timed_out
                ));
            }
            report.outcomes.push(outcome);
        }
    }
    if report.outcomes.is_empty() {
        report
            .failures
            .push("no compiler path supplied to qualify against".into());
    }
    let control = if report.passed() {
        CompileControl::Qualified(QualifiedControl {
            platform,
            compilers: inputs.compilers,
        })
    } else {
        CompileControl::Unqualified {
            platform,
            reason: report.failures.join("; "),
        }
    };
    (control, report)
}

pub fn qualify_recorded(
    state: &Path,
    compilers: &CompilerSet,
    interpreter: Option<PathBuf>,
    build: &str,
) -> Result<CompileControl, String> {
    let paths: Vec<String> = compilers
        .compilers
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let mut parts = vec![build];
    parts.extend(paths.iter().map(String::as_str));
    let key = digest_parts(&parts);
    let folder = state.join("sensors");
    let record = folder.join("compile_control.json");
    let recorded = std::fs::read(&record)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|value| value["key"].as_str() == Some(key.as_str()));
    if let Some(value) = recorded {
        return Ok(if value["passed"].as_bool() == Some(true) {
            CompileControl::Qualified(QualifiedControl {
                platform: platform_name(),
                compilers: compilers.clone(),
            })
        } else {
            CompileControl::Unqualified {
                platform: platform_name(),
                reason: value["reason"].as_str().unwrap_or_default().to_owned(),
            }
        });
    }
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let work = tempfile::Builder::new()
        .prefix("qualify-")
        .tempdir_in(&folder)
        .map_err(|error| error.to_string())?;
    let probe_dir = work.path().join("probe");
    let scratch = work.path().join("scratch");
    std::fs::create_dir_all(probe_dir.join("src")).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&scratch).map_err(|error| error.to_string())?;
    for (name, text) in PROBE_FILES {
        std::fs::write(probe_dir.join(name), text).map_err(|error| error.to_string())?;
    }
    let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
    let spec = AnalyserSpec {
        program: interpreter.clone().unwrap_or_else(|| shell.into()),
        args: Vec::new(),
        cwd: probe_dir.clone(),
        helpers: Vec::new(),
        rustright_client: None,
        read_roots: Vec::new(),
        write_roots: Vec::new(),
        env: Vec::new(),
    };
    let (control, report) = qualify(QualificationInputs {
        spec,
        compilers: compilers.clone(),
        probe_dir: &probe_dir,
        scratch: &scratch,
        interpreter,
        authority: ResourceAuthority::new(ResourceProfile::Practical),
    });
    let value = json!({
        "key": key,
        "platform": report.platform,
        "passed": report.passed(),
        "reason": report.failures.join("; "),
    });
    rightkit_fs::atomic_write(&record, value.to_string().as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(control)
}

pub struct SensorLaunch<'a> {
    pub control: &'a CompileControl,
    pub tool: &'a SensorTool,
    pub spec: &'a AnalyserSpec,
}

fn require_qualified(control: &CompileControl) -> Result<&QualifiedControl, LaunchRefusal> {
    match control {
        CompileControl::Qualified(qualified) => Ok(qualified),
        CompileControl::Unqualified { reason, .. } => {
            Err(LaunchRefusal::Unqualified(reason.clone()))
        }
    }
}

pub fn launch_sensor(
    sandbox: &Sandbox,
    launch: SensorLaunch<'_>,
) -> Result<rightkit_sandbox::SandboxedChild, LaunchRefusal> {
    let qualified = require_qualified(launch.control)?;
    if launch.tool.authority == ToolAuthority::CompileCapable && !launch.tool.tier.needs_resident()
    {
        return Err(LaunchRefusal::RoutedToRustRight {
            tool: launch.tool.name.to_string(),
        });
    }
    let policy = analyser_policy(launch.spec, qualified.compilers());
    let command = SandboxCommand::new(launch.spec.program.clone())
        .args(launch.spec.args.clone())
        .cwd(launch.spec.cwd.clone());
    Ok(sandbox.spawn_piped(&policy, command)?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustRightRequest {
    pub check: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub class_a_receipt: String,
}

pub fn rustright_request(
    control: &CompileControl,
    tool: &SensorTool,
    scope: &Path,
    grant: Option<&CompileGrant>,
) -> Result<RustRightRequest, LaunchRefusal> {
    require_qualified(control)?;
    let grant = grant.ok_or_else(|| LaunchRefusal::CompileWithoutGrant {
        tool: tool.name.to_string(),
    })?;
    if grant.check != tool.name || !scope.starts_with(&grant.scope) {
        return Err(LaunchRefusal::GrantScopeMismatch {
            tool: tool.name.to_string(),
        });
    }
    Ok(RustRightRequest {
        check: tool.name.to_string(),
        program: tool.program.to_string(),
        args: tool.args.iter().map(|arg| (*arg).to_string()).collect(),
        cwd: scope.to_path_buf(),
        class_a_receipt: grant.class_a_receipt.clone(),
    })
}
