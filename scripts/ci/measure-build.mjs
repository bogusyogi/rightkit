// Measures one RightKit crate's build phase by phase on this machine: wall time, CPU time (user + system of what it starts)
// and the share of waiting, 1 - CPU / (wall x cores). Measurement only: it publishes nothing and holds no secret.
// Linking is not measured: Cargo's timing report is HTML and its JSON form is unstable, so no exact figure is taken.
import { execFile, spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

export const SCHEMA = "rightkit.measure-build/1";
const NAMES = ["logs", "http", "approvals", "agent-task-contract", "pty", "agent-server", "code-audit-engine", "repo-graph",
  "agent-coding-tools", "context-runtime", "daemon", "models", "tauri-shell", "sandbox", "agent-orchestration", "github",
  "sync-keys", "motion", "mail-tauri", "search"];
export const DEFAULT_CRATES = NAMES.map((name) => `rightkit-${name}`);
const CRATE = /^rightkit-[a-z0-9-]+$/;
const execFileP = promisify(execFile);

/** The crates named by a space-separated list; the default twenty when the list is empty. Refuses a name that is not rightkit-<name>. */
export function crateList(text) {
  const names = text.trim() === "" ? DEFAULT_CRATES : text.trim().split(/\s+/);
  const bad = names.filter((name) => !CRATE.test(name));
  if (bad.length > 0) throw new Error(`not rightkit-<name> crates: ${bad.join(" ")}`);
  if (new Set(names).size !== names.length) throw new Error("a crate is named twice");
  return names;
}

/** The profiles a job measures, in order: both means release then dev. */
export const profilesOf = (profile) => (profile === "both" ? ["release", "dev"] : [profile]);

/** Programs side by side: half the cores, at least one. */
export const widthOf = (cores) => Math.max(1, Math.floor(cores / 2));

/** 1 - CPU / (wall x threads), rounded to 0.001; null when a time is missing or zero. Below 0 is possible when a clock is coarse. */
export function waitingShare(cpu, wall, threads) {
  if (cpu === null || !(wall > 0) || !(threads > 0)) return null;
  return Math.round((1 - cpu / (wall * threads)) * 1000) / 1000;
}

/** CPU seconds from the last `user` and `sys` lines of a POSIX `time -p` report, or null when there is none. */
export function parseTimeReport(text) {
  const user = [...text.matchAll(/^user ([0-9.]+)\s*$/gm)].at(-1);
  const sys = [...text.matchAll(/^sys ([0-9.]+)\s*$/gm)].at(-1);
  return user && sys ? Number(user[1]) + Number(sys[1]) : null;
}

/** The programs that passed when run one by one and failed when run side by side: the names of the red ones only. */
export function redOnlyTogether(serial, together) {
  return together.filter((p) => p.code !== 0 && serial.some((s) => s.name === p.name && s.code === 0)).map((p) => p.name);
}

/** Runs a program, timing it with its children: `/usr/bin/time -p` on Linux and macOS, PowerShell's process times on Windows. */
function timed(cmd, args, { cwd, env, out, err }) {
  const started = performance.now();
  const seconds = () => (performance.now() - started) / 1000;
  if (process.platform === "win32") {
    const script = "$a = ConvertFrom-Json $env:M_ARGS; $p = Start-Process -FilePath $env:M_CMD -ArgumentList $a -WorkingDirectory $env:M_DIR "
      + "-RedirectStandardOutput $env:M_OUT -RedirectStandardError $env:M_ERR -NoNewWindow -PassThru -Wait; "
      + 'Write-Output "$($p.ExitCode) $($p.TotalProcessorTime.TotalSeconds)"';
    const child = spawn("pwsh", ["-NoProfile", "-Command", script], {
      cwd, env: { ...env, M_CMD: cmd, M_ARGS: JSON.stringify(args), M_DIR: cwd, M_OUT: out, M_ERR: err }, stdio: ["ignore", "pipe", "ignore"],
    });
    let text = "";
    child.stdout.on("data", (chunk) => { text += chunk; });
    return new Promise((resolve) => child.on("error", () => resolve({ code: 127, wall: seconds(), cpu: null })).on("close", () => {
      const [code, cpu] = text.trim().split(/\s+/).map(Number);
      resolve({ code: Number.isFinite(code) ? code : 1, wall: seconds(), cpu: Number.isFinite(cpu) ? cpu : null });
    }));
  }
  const outFd = fs.openSync(out, "a");
  const errFd = fs.openSync(err, "a");
  const child = spawn("/usr/bin/time", ["-p", cmd, ...args], { cwd, env, stdio: ["ignore", outFd, errFd] });
  return new Promise((resolve) => {
    const end = () => { fs.closeSync(outFd); fs.closeSync(errFd); };
    child.on("error", () => { end(); resolve({ code: 127, wall: seconds(), cpu: null }); });
    child.on("close", (code) => {
      end();
      // time -p writes its report last, after the program's own output
      resolve({ code: code ?? 128, wall: seconds(), cpu: parseTimeReport(fs.readFileSync(err, "utf8")) });
    });
  });
}

/** A crate's build measured phase by phase. Each profile starts from an empty target folder; `cargo` may be a stand-in (tests). */
export async function measureCrate({ crate, profile, system, commit, root, out, cargo = "cargo", width }) {
  const cores = os.cpus().length;
  const threads = cores;
  const lanes = width ?? widthOf(cores);
  const meta = JSON.parse((await execFileP(cargo, ["metadata", "--no-deps", "--format-version", "1"], { cwd: root })).stdout);
  const manifest = meta.packages.find((pkg) => pkg.name === crate)?.manifest_path;
  if (!manifest) throw new Error(`${crate} is not a package of this commit`);
  const crateDir = path.dirname(manifest);
  const rows = [], redOnly = [];
  const row = (p, phase, program, wall, cpu, status = "pass") => rows.push({ crate, profile: p, phase, program, wall: round(wall), cpu: cpu === null ? null : round(cpu), threads, share_waiting: waitingShare(cpu, wall, threads), status });
  for (const p of profilesOf(profile)) {
    const target = path.join(out, `target-${p}`);
    fs.mkdirSync(target, { recursive: true });
    const env = { ...process.env, CARGO_TARGET_DIR: target };
    const flags = p === "release" ? ["--release"] : [];
    const logs = (name) => ({ out: path.join(out, `${p}-${name}.out`), err: path.join(out, `${p}-${name}.err`) });
    const phase = async (name, args) => {
      const files = logs(name);
      const result = await timed(cargo, args, { cwd: crateDir, env, ...files });
      return { ...result, files, status: result.code === 0 ? "pass" : "fail" };
    };
    const withDeps = await phase("library-with-dependencies", ["build", "-p", crate, "--lib", ...flags]);
    row(p, "library-with-dependencies", "", withDeps.wall, withDeps.cpu, withDeps.status);
    // the crate's own library again, its dependencies already built: touching the source makes Cargo compile the crate alone
    const lib = path.join(crateDir, "src", "lib.rs");
    if (fs.existsSync(lib)) {
      const now = new Date();
      fs.utimesSync(lib, now, now);
      const own = await phase("library-own", ["build", "-p", crate, "--lib", ...flags]);
      row(p, "library-own", "", own.wall, own.cpu, own.status);
      row(p, "dependencies (derived)", "", withDeps.wall - own.wall, withDeps.cpu === null || own.cpu === null ? null : withDeps.cpu - own.cpu, "derived");
    }
    const clippy = await phase("clippy", ["clippy", "-p", crate, "--lib", ...flags]);
    row(p, "clippy", "", clippy.wall, clippy.cpu, clippy.status);
    // the test programs: Cargo names them in its JSON; Gate starts them, not Cargo
    const built = await phase("tests-build", ["test", "-p", crate, "--no-run", "--message-format=json", ...flags]);
    row(p, "tests-build", "", built.wall, built.cpu, built.status);
    const programs = fs.readFileSync(built.files.out, "utf8").split("\n").flatMap((line) => {
      const m = line.trim().startsWith("{") ? JSON.parse(line) : null;
      return m?.reason === "compiler-artifact" && m.profile?.test && m.executable ? [{ name: `${m.target.name} (${m.target.kind[0]})`, exe: m.executable }] : [];
    });
    const serial = [];
    for (const program of programs) {
      const r = await timed(program.exe, [], { cwd: crateDir, env: process.env, out: path.join(out, `${p}-${slug(program.name)}.out`), err: path.join(out, `${p}-${slug(program.name)}.err`) });
      serial.push({ name: program.name, code: r.code });
      row(p, "program alone", program.name, r.wall, r.cpu, r.code === 0 ? "pass" : "fail");
    }
    // all test programs at once, each with its own temp folder, width at most half the cores
    const together = [], started = performance.now();
    const queue = [...programs];
    const worker = async () => {
      while (queue.length > 0) {
        const program = queue.shift();
        const tmp = fs.mkdtempSync(path.join(out, "tmp-"));
        const penv = { ...process.env, TMPDIR: tmp, TMP: tmp, TEMP: tmp };
        const r = await timed(program.exe, [], { cwd: crateDir, env: penv, out: path.join(out, `${p}-together-${slug(program.name)}.out`), err: path.join(out, `${p}-together-${slug(program.name)}.err`) });
        together.push({ name: program.name, code: r.code });
        row(p, "side by side", program.name, r.wall, r.cpu, r.code === 0 ? "pass" : "fail");
      }
    };
    await Promise.all(Array.from({ length: Math.min(lanes, programs.length) }, worker));
    const elapsed = (performance.now() - started) / 1000;
    const cpuSum = rows.filter((r) => r.profile === p && r.phase === "side by side").reduce((sum, r) => sum + (r.cpu ?? 0), 0);
    row(p, "side by side (all together)", `width ${lanes}`, elapsed, cpuSum);
    redOnly.push(...redOnlyTogether(serial, together).map((name) => ({ profile: p, program: name })));
  }
  const result = { schema: SCHEMA, commit, system, crate, profile, cores, width: lanes, linking: "not measured", rows, red_only_together: redOnly };
  fs.writeFileSync(path.join(out, "measure-build.json"), `${JSON.stringify(result, null, 2)}\n`);
  return result;
}

const round = (v) => Math.round(v * 1000) / 1000;
const slug = (name) => name.replace(/[^A-Za-z0-9_-]+/g, "-");

/** A Markdown table of the rows, for the job summary. */
export function summaryTable(result) {
  const lines = ["| crate | profile | phase | program | wall s | CPU s | waiting share | status |", "|---|---|---|---|---|---|---|---|"];
  for (const r of result.rows) lines.push(`| ${r.crate} | ${r.profile} | ${r.phase} | ${r.program} | ${r.wall} | ${r.cpu ?? "n/a"} | ${r.share_waiting ?? "n/a"} | ${r.status} |`);
  lines.push("", `Linking: ${result.linking}. Red only side by side: ${result.red_only_together.map((r) => `${r.profile} ${r.program}`).join(", ") || "none"}.`);
  return lines.join("\n");
}

function argsOf(list) {
  const out = {};
  for (let i = 0; i < list.length; i += 2) out[list[i].replace(/^--/, "")] = list[i + 1];
  return out;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [command, ...rest] = process.argv.slice(2);
  if (command === "matrix") {
    process.stdout.write(JSON.stringify({ crate: crateList(rest[0] ?? "") }));
  } else if (command === "run") {
    const a = argsOf(rest);
    const root = path.resolve(a.root ?? ".");
    const out = path.resolve(a.out);
    fs.mkdirSync(out, { recursive: true });
    const result = await measureCrate({ crate: a.crate, profile: a.profile, system: a.system, commit: a.commit, root, out, width: a.width ? Number(a.width) : undefined });
    if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, `## ${a.crate} (${a.system}, ${a.profile})\n\n${summaryTable(result)}\n`);
  } else {
    process.stderr.write("usage: measure-build.mjs matrix [crates] | run --crate C --profile P --system S --commit SHA --out DIR [--root DIR] [--width N]\n");
    process.exitCode = 2;
  }
}
