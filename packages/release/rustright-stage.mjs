#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
// `right-release rustright-stage` (#1465) is the RightKit entry to RustRight's own stage scripts: tools/install/xps-stage.ps1 on Windows and
// tools/install/mac-local-stage.sh on macOS. They take the four binaries (broker, client, watchdog, installer) from the gate's compile output
// for HEAD through `rustright-install gate-output`, sign them, stage, approve, and write the cutover script that also rotates the gate's broker
// pin. Those scripts are the one implementation: an earlier copy of their steps here drifted (it needed the removed gate-output.mjs and staged
// no watchdog, #1993), so this command runs them and does nothing else, apart from running the cutover script they wrote when asked.
import { existsSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawnSync } from "./background-process.mjs";

export class RustrightStageError extends Error {
  constructor(message) { super(message); this.name = "RustrightStageError"; this.code = "RK_RUSTRIGHT_STAGE"; }
}
const fail = (message) => { throw new RustrightStageError(message); };
const HERE = path.dirname(fileURLToPath(import.meta.url));

export function parseKeyValueLines(output) {
  const map = new Map();
  for (const line of String(output).split(/\r?\n/)) { const at = line.indexOf("="); if (at > 0) map.set(line.slice(0, at), line.slice(at + 1)); }
  return map;
}

export function parseRustrightStageArgs(argv, { platform = process.platform } = {}) {
  const opts = { repo: process.cwd(), scratch: platform === "win32" ? "D:\\scratch\\rustright-install" : "/Volumes/D/scratch/rustright-install", cutover: false, apply: false, configNext: null, splitControlRoot: false };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (flag === "--cutover") opts.cutover = true;
    else if (flag === "--apply") opts.apply = true;
    else if (flag === "--split-control-root") opts.splitControlRoot = true;
    else if (["--repo", "--scratch", "--config-next"].includes(flag)) {
      if (argv[i + 1] === undefined || argv[i + 1].startsWith("--")) fail(`${flag} needs a value`);
      opts[flag === "--config-next" ? "configNext" : flag.slice(2)] = argv[i + 1]; i += 1;
    } else fail(`unknown argument: ${flag}`);
  }
  if (opts.apply && !opts.cutover) fail("--apply belongs to --cutover");
  if (opts.configNext && !path.isAbsolute(opts.configNext)) fail("--config-next must be an absolute candidate config file");
  return opts;
}

// The stage script and its arguments for this host, from the RustRight checkout at opts.repo.
export function stageCommand(opts, { platform = process.platform, signer = path.join(HERE, "sign-windows.mjs") } = {}) {
  const repo = path.resolve(opts.repo);
  const scratch = path.resolve(opts.scratch);
  if (platform === "win32") {
    const script = path.join(repo, "tools", "install", "xps-stage.ps1");
    return { script, command: "pwsh", args: ["-NoProfile", "-NonInteractive", "-File", script, "-Scratch", scratch, "-Signer", signer, ...(opts.splitControlRoot ? ["-SplitControlRoot"] : [])], repo, scratch };
  }
  if (platform === "darwin") {
    if (opts.splitControlRoot) fail("--split-control-root is a Windows migration (xps-stage.ps1 -SplitControlRoot)");
    const script = path.join(repo, "tools", "install", "mac-local-stage.sh");
    return { script, command: "/bin/bash", args: [script, scratch], repo, scratch };
  }
  return fail(`rustright-stage runs on macOS or Windows, not ${platform}`);
}

// The cutover script the stage wrote, with this command's --config-next and --apply in each platform's spelling.
export function cutoverCommand(cutoverScript, opts, { platform = process.platform } = {}) {
  if (platform === "win32") return { command: "pwsh", args: ["-NoProfile", "-NonInteractive", "-File", cutoverScript, ...(opts.configNext ? ["-ConfigNext", opts.configNext] : []), ...(opts.apply ? ["-Apply"] : [])] };
  return { command: "/bin/bash", args: [cutoverScript, ...(opts.configNext ? ["--config-next", opts.configNext] : []), ...(opts.apply ? ["--apply"] : [])] };
}

export function stageRustright(opts, deps = {}) {
  const { run = spawnSync, platform = process.platform, log = (line) => console.log(line), exists = existsSync, mkdir = (dir) => mkdirSync(dir, { recursive: true }) } = deps;
  const stage = stageCommand(opts, { platform, ...(deps.signer ? { signer: deps.signer } : {}) });
  if (!exists(stage.script)) fail(`${stage.script} is missing: ${stage.repo} is not a RustRight checkout`);
  mkdir(stage.scratch);
  const result = run(stage.command, stage.args, { cwd: stage.repo, encoding: "utf8", windowsHide: true, shell: false, maxBuffer: 64 * 1024 * 1024 });
  for (const line of String(result?.stdout ?? "").split(/\r?\n/)) if (line) log(line);
  if (result?.error || result?.status !== 0) fail(`${path.basename(stage.script)} failed (${result?.error?.message ?? `exit ${result?.status}`})${result?.stderr ? `: ${String(result.stderr).trim().slice(-800)}` : ""}`);
  const lines = parseKeyValueLines(result.stdout);
  const staged = lines.get("staged");
  const cutoverScript = lines.get("cutover");
  if (!staged) fail(`${path.basename(stage.script)} printed no staged= line`);
  if (!cutoverScript) fail(`${path.basename(stage.script)} printed no cutover= line`);
  let cutoverStatus = null;
  if (opts.cutover) {
    const cutover = cutoverCommand(cutoverScript, opts, { platform });
    const ran = run(cutover.command, cutover.args, { cwd: stage.repo, stdio: "inherit", windowsHide: true, shell: false });
    cutoverStatus = ran?.status ?? 1;
    if (cutoverStatus !== 0) fail(`the cutover script ${cutoverScript} exited ${cutoverStatus}`);
  }
  return { staged, cutoverScript, cutoverStatus };
}

export function main(argv = process.argv.slice(2)) {
  try { stageRustright(parseRustrightStageArgs(argv)); return 0; } catch (error) {
    console.error(`right-release rustright-stage: ${error.message}`);
    return error instanceof RustrightStageError ? 1 : 2;
  }
}

if (invokedDirectly(import.meta.url)) process.exitCode = main();
