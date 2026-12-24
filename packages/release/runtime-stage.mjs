#!/usr/bin/env node
// Runtime staging that a `sidecars` kind cannot express, from config `runtimeStage`:
//   right-release runtime-stage prepare --platform mac|win   the platform's steps, in the order declared
//   right-release runtime-stage binary <name> --platform mac|win   verify a vendored program against its pin, then copy it
//     (`ffmpegLgpl: true` also holds it to the LGPL rule `sidecars` applies)
// Step types: mkdir, hostArch, remove, refuse, pinnedTree (a pinned zip that unpacks to a program with a folder beside
// it, which `remote` cannot stage because it extracts one member), keepArch, writeJson.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { doorRefusal } from "./door.mjs";
import { ffmpegConfigurationProblem, ffmpegEncoderProblem } from "./ffmpeg-license.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { CommandSpecError, loadAppConfig, relativeInside } from "./command-spec.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";

const fail = (message) => { throw new CommandSpecError(message); };
const sha256 = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const capture = (cmd, args) => spawnSync(cmd, args, { encoding: "utf8", windowsHide: true });
const lipoArchs = (run, file) => run("lipo", ["-archs", file]).stdout?.trim() ?? "";
const readJson = (file) => JSON.parse(fs.readFileSync(file, "utf8"));

// A path a step writes or deletes: inside the app, and never the app itself.
const inApp = (appRoot, value, label) => {
  const target = path.join(appRoot, relativeInside(value, label));
  if (path.relative(appRoot, target) === "") fail(`${label} must not be the app root`);
  return target;
};

async function stagePinnedTree(spec, { appRoot, env, platform, fetch, run }) {
  let exe = spec.sourceEnv ? env[spec.sourceEnv] : undefined;
  if (!exe) {
    const pin = readJson(path.join(appRoot, relativeInside(spec.pinFile, "pinnedTree.pinFile")));
    if (spec.updateTool) {
      const update = readJson(path.join(appRoot, ".rightkit", "update.json"));
      const tool = update.sources.find((source) => source.kind === "tool" && source.name === spec.updateTool);
      if (!tool?.pin) fail(`no ${spec.updateTool} pin in .rightkit/update.json`);
      if (tool.pin !== pin.version) fail(`${spec.pinFile} is ${pin.version} but .rightkit/update.json pins ${spec.updateTool} ${tool.pin}`);
    }
    const expected = pin.assets?.[spec.asset]?.replace(/^sha256:/, "");
    if (!expected) fail(`${spec.pinFile} has no digest for ${spec.asset}`);
    const cache = inApp(appRoot, spec.cacheDir, "pinnedTree.cacheDir");
    fs.rmSync(cache, { recursive: true, force: true });
    fs.mkdirSync(path.join(cache, "extract"), { recursive: true });
    const url = spec.url.replaceAll("{version}", pin.version).replaceAll("{asset}", spec.asset);
    const response = await fetch(url, { redirect: "follow" });
    if (!response.ok || !response.url.startsWith("https://")) fail(`${spec.asset} ${pin.version} download failed (${response.status})`);
    const zip = path.join(cache, spec.asset);
    fs.writeFileSync(zip, Buffer.from(await response.arrayBuffer()));
    if (sha256(zip) !== expected) fail(`${spec.asset} ${pin.version} SHA-256 mismatch`);
    const tar = platform === "win" ? path.win32.join(env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "/usr/bin/tar";
    const extracted = run(tar, ["-xf", zip, "-C", path.join(cache, "extract")]);
    if (extracted.status !== 0) fail(`extract ${spec.asset} failed: ${extracted.stderr}`);
    exe = path.join(cache, "extract", spec.archiveExe);
  }
  if (!fs.existsSync(exe)) fail(`${spec.stagedName} executable not found: ${exe}`);
  const tree = path.join(path.dirname(exe), spec.tree);
  if (!fs.statSync(tree, { throwIfNoEntry: false })?.isDirectory()) fail(`no ${spec.tree} folder beside ${exe}; it must be the one-folder build`);
  const dest = inApp(appRoot, spec.dest, "pinnedTree.dest");
  const program = path.join(dest, spec.stagedName);
  fs.mkdirSync(dest, { recursive: true });
  fs.copyFileSync(exe, program);
  fs.chmodSync(program, 0o755);
  const treeDest = inApp(appRoot, `${spec.dest}/${spec.tree}`, "pinnedTree.tree");
  fs.rmSync(treeDest, { recursive: true, force: true });
  fs.cpSync(tree, treeDest, { recursive: true, verbatimSymlinks: true });
  if (spec.probeArgs && run(program, spec.probeArgs).status !== 0) fail(`staged ${spec.stagedName} failed ${spec.probeArgs.join(" ")}`);
}

export async function prepareRuntime({ appRoot, config, platform, env = process.env, fetch = globalThis.fetch, run = capture, arch = process.arch }) {
  const steps = config?.runtimeStage?.prepare?.[platform];
  if (!Array.isArray(steps) || !steps.length) fail(`runtimeStage.prepare.${platform} must be a non-empty list of steps`);
  for (const step of steps) {
    if (step.type === "mkdir") fs.mkdirSync(inApp(appRoot, step.path, "mkdir.path"), { recursive: true });
    else if (step.type === "hostArch") {
      if (!step.allow.includes(arch)) fail(`${step.reason}; this host is ${arch}`);
    } else if (step.type === "remove") {
      for (const value of step.paths) fs.rmSync(inApp(appRoot, value, "remove.paths"), { recursive: true, force: true });
    } else if (step.type === "refuse") {
      if (fs.existsSync(path.join(appRoot, relativeInside(step.path, "refuse.path")))) fail(`${step.reason}; remove ${step.path}`);
    } else if (step.type === "pinnedTree") {
      await stagePinnedTree(step, { appRoot, env, platform, fetch, run });
    } else if (step.type === "keepArch") {
      const dir = inApp(appRoot, step.dir, "keepArch.dir");
      for (const name of fs.readdirSync(dir)) if (lipoArchs(run, path.join(dir, name)) !== step.arch) fs.rmSync(path.join(dir, name));
    } else if (step.type === "writeJson") {
      const file = inApp(appRoot, step.path, "writeJson.path");
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, `${JSON.stringify(step.value, null, 2)}\n`);
    } else fail(`unknown runtimeStage step type: ${step.type}`);
  }
}

export function stageVerifiedBinary({ appRoot, config, name, platform, env = process.env, run = capture }) {
  const spec = config?.runtimeStage?.binaries?.[name]?.[platform];
  if (!spec) fail(`runtimeStage.binaries.${name}.${platform} is not declared`);
  const pins = readJson(path.join(appRoot, relativeInside(spec.pinFile, "pinFile")));
  const pin = spec.pinKey.split(".").reduce((value, key) => value?.[key], pins);
  if (!pin?.sha256) fail(`missing trusted ${name} pin ${spec.pinKey} in ${spec.pinFile}`);
  // The default source may sit beside the checkout (a vendor folder); it is only read, and only the pinned bytes pass.
  const source = env[spec.sourceEnv] ?? path.resolve(appRoot, spec.source.replaceAll("{file}", pin.file));
  if (!fs.existsSync(source)) fail(`${name} not found at ${source}; set ${spec.sourceEnv}`);
  if (sha256(source) !== pin.sha256) fail(`${source} does not match the ${name} pin`);
  const out = inApp(appRoot, spec.output, "output");
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.copyFileSync(source, out);
  fs.chmodSync(out, 0o755);
  // Fail closed: a program that does not run proves nothing about how it was built.
  const probe = (args) => {
    const result = run(out, args);
    if (result.status !== 0) fail(`staged ${name} failed ${args.join(" ")}`);
    return `${result.stdout}\n${result.stderr}`;
  };
  if (spec.ffmpegLgpl === true) {
    const configuration = /^\s*configuration:(.*)$/m.exec(probe(["-version"]))?.[1] ?? "";
    const problem = ffmpegConfigurationProblem(configuration) ?? ffmpegEncoderProblem(probe(["-hide_banner", "-encoders"]));
    if (problem) fail(`staged ${name} ${problem}`);
  }
  for (const check of spec.checks ?? []) {
    const found = new RegExp(check.pattern, check.flags ?? "").test(probe(check.args));
    if (found === (check.forbid === true)) fail(check.reason);
  }
  if (spec.arch && lipoArchs(run, out) !== spec.arch) fail(`${name} must be ${spec.arch}-only`);
  return out;
}

export async function main(argv = process.argv.slice(2), { doorRefusal: refuse = doorRefusal } = {}) {
  const [mode, ...rest] = argv;
  const name = mode === "binary" ? rest.shift() : undefined;
  const flags = { config: defaultReleaseConfigFile() };
  for (let i = 0; i < rest.length; i += 2) {
    if (!["--platform", "--config"].includes(rest[i]) || !rest[i + 1]) fail(`unknown runtime-stage argument: ${rest[i]}`);
    flags[rest[i].slice(2)] = rest[i + 1];
  }
  if (!["prepare", "binary"].includes(mode) || !["mac", "win"].includes(flags.platform)) {
    fail("usage: runtime-stage prepare|binary <name> --platform mac|win [--config <file>]");
  }
  const { config, appRoot } = await loadAppConfig(flags.config);
  const refusal = refuse({ cwd: appRoot, command: "right-release runtime-stage" });
  if (refusal) fail(refusal);
  if (mode === "prepare") await prepareRuntime({ appRoot, config, platform: flags.platform });
  else stageVerifiedBinary({ appRoot, config, name, platform: flags.platform });
  return 0;
}

if (invokedDirectly(import.meta.url)) {
  main().then((code) => { process.exitCode = code; }, (error) => {
    console.error(`right-release runtime-stage: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
}
