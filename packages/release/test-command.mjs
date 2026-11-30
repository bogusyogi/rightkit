#!/usr/bin/env node
import { existsSync, readFileSync, rmSync } from "node:fs";
import { buildLaunch } from "./build-launch.mjs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { spawn } from "./background-process.mjs";
import { CommandSpecError, loadAppConfig, resolveInvocation, validateStep } from "./command-spec.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";
import { fsListRustFiles } from "./signing-files.mjs";
import { SuiteSigningError, assertPlanSigningPolicy, assertSuiteSigningPolicy } from "./suite-signing-policy.mjs";

const fail = (message) => { throw new CommandSpecError(message); };
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const NAME = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const PREFIX = /^[a-z][a-z0-9_]*$/;
const uniq = (...lists) => [...new Set(lists.flatMap((list) => list ?? []))];

export function parseTestArgs(argv) {
  const opts = { config: defaultReleaseConfigFile(), suites: [], runner: undefined, list: false, json: false, passthrough: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--") { opts.passthrough = argv.slice(i + 1); break; }
    if (arg === "--config" || arg === "--suite" || arg === "--runner" || arg === "--platform") {
      const value = argv[i + 1];
      if (!value || value.startsWith("--")) throw new Error(`${arg} needs a value`);
      if (arg === "--suite") opts.suites.push(...value.split(",").filter(Boolean));
      else if (arg === "--platform") opts.platform = value;
      else opts[arg.slice(2)] = value;
      i += 1;
    } else if (arg === "--list") opts.list = true;
    else if (arg === "--json") opts.json = true;
    else throw new Error(`unknown test argument: ${arg}`);
  }
  return opts;
}

function mergeRunner(runner, entry) {
  const { name: _name, runner: _runner, journeys: _journeys, requires: _requires, ...own } = entry;
  return {
    ...runner,
    ...own,
    args: [...(runner?.args ?? []), ...(own.args ?? [])],
    nodeFlags: uniq(runner?.nodeFlags, own.nodeFlags),
    nodeOptions: uniq(runner?.nodeOptions, own.nodeOptions),
    env: { ...(runner?.env ?? {}), ...(own.env ?? {}) },
    ...(runner?.node !== undefined && own.cmd !== undefined ? { node: undefined } : {}),
    ...(runner?.cmd !== undefined && own.node !== undefined ? { cmd: undefined } : {}),
  };
}

function expandJourneys(spec, label, appRoot) {
  if (!isObject(spec)) fail(`${label}.journeys must be an object`);
  const unknown = Object.keys(spec).filter((key) => !["file", "key", "chunk", "flag"].includes(key));
  if (unknown.length) fail(`${label}.journeys has unknown key(s): ${unknown.join(", ")} (allowed: file, key, chunk, flag)`);
  if (typeof spec.file !== "string" || !spec.file.trim()) fail(`${label}.journeys.file must be a relative JSON path`);
  if (!Number.isInteger(spec.chunk) || spec.chunk < 1) fail(`${label}.journeys.chunk must be a positive integer`);
  if (typeof spec.flag !== "string" || !spec.flag.startsWith("--")) fail(`${label}.journeys.flag must be a flag such as --journey`);
  let data;
  try { data = JSON.parse(readFileSync(path.resolve(appRoot, spec.file), "utf8")); }
  catch (error) { fail(`${label}.journeys.file cannot be read: ${error.message}`); }
  const list = (spec.key ?? "journeys") === "" ? data : data?.[spec.key ?? "journeys"];
  if (!Array.isArray(list) || list.some((item) => typeof item !== "string" || item.includes(","))) fail(`${label}.journeys: ${spec.file} must hold a list of names without commas under "${spec.key ?? "journeys"}"`);
  const chunks = [];
  for (let index = 0; index < list.length; index += spec.chunk) chunks.push(list.slice(index, index + spec.chunk));
  return chunks.map((names) => [spec.flag, names.join(",")]);
}

export function planTests(config, { suites = [], runner, passthrough = [], appRoot }) {
  const tests = config?.tests;
  if (!isObject(tests)) fail("the config declares no tests");
  const unknown = Object.keys(tests).filter((key) => !["suites", "runners", "eventPrefix"].includes(key));
  if (unknown.length) fail(`tests has unknown key(s): ${unknown.join(", ")} (allowed: suites, runners, eventPrefix)`);
  const runners = tests.runners ?? {};
  if (!isObject(runners)) fail("tests.runners must be an object");
  for (const [name, spec] of Object.entries(runners)) {
    if (!NAME.test(name)) fail(`tests.runners.${name}: names use letters, digits, . _ -`);
    validateStep(spec, `tests.runners.${name}`);
  }
  if (runner !== undefined) {
    if (!runners[runner]) fail(`unknown runner: ${runner} (declared: ${Object.keys(runners).join(", ") || "none"})`);
    if (suites.length) fail("use --runner or --suite, not both");
    const step = mergeRunner(runners[runner], {});
    return [{ name: runner, group: runner, step, extraArgs: [...passthrough] }];
  }
  if (!Array.isArray(tests.suites) || tests.suites.length === 0) fail("tests.suites must be a non-empty list");
  const planned = [];
  const seen = new Set();
  const declared = new Set();
  tests.suites.forEach((entry, index) => {
    const label = `tests.suites[${index}]`;
    validateStep(entry, label, ["name", "runner", "journeys", "requires"]);
    if (entry.requires !== undefined && (!Array.isArray(entry.requires) || entry.requires.some((r) => typeof r !== "string" || !declared.has(r)))) fail(`${label}.requires must be a list of earlier suite names`);
    if (typeof entry.name !== "string" || !NAME.test(entry.name)) fail(`${label}.name must be set (letters, digits, . _ -)`);
    if (entry.runner !== undefined && !runners[entry.runner]) fail(`${label}.runner names an undeclared runner: ${entry.runner}`);
    const base = mergeRunner(entry.runner === undefined ? undefined : runners[entry.runner], entry);
    if (base.cmd === undefined && base.node === undefined) fail(`${label} needs cmd, node or a runner that has one`);
    const variants = entry.journeys === undefined
      ? [{ name: entry.name, extra: [] }]
      : expandJourneys(entry.journeys, label, appRoot).map((extra, chunk) => ({ name: `${entry.name}-${chunk + 1}`, extra }));
    if (declared.has(entry.name)) fail(`${label}: duplicate suite name ${entry.name}`);
    declared.add(entry.name);
    for (const variant of variants) {
      if (seen.has(variant.name)) fail(`${label}: duplicate suite name ${variant.name}`);
      seen.add(variant.name);
      planned.push({ name: variant.name, group: entry.name, step: { ...base, args: [...base.args, ...variant.extra] }, extraArgs: [], ...(Array.isArray(entry.requires) ? { requires: [...entry.requires] } : {}) });
    }
  });
  let selected = planned;
  if (suites.length) {
    selected = planned.filter((item) => suites.includes(item.name) || suites.includes(item.group));
    const missing = suites.filter((name) => !planned.some((item) => item.name === name || item.group === name));
    if (missing.length) fail(`unknown suite: ${missing.join(", ")} (declared: ${[...new Set(planned.map((item) => item.group))].join(", ")})`);
  }
  if (passthrough.length) {
    if (selected.length !== 1) fail("arguments after -- need exactly one selected suite (or use --runner)");
    selected = [{ ...selected[0], extraArgs: [...passthrough] }];
  }
  return selected;
}

export function eventPrefix(config) {
  const prefix = config?.tests?.eventPrefix ?? "test";
  if (typeof prefix !== "string" || !PREFIX.test(prefix)) fail("tests.eventPrefix must be lower-case letters, digits and underscores");
  return prefix;
}

export async function runSuites(plan, { appRoot, prefix = "test", env = process.env, spawnFn = spawn, log = console.log, errLog = console.error, door = buildLaunch, config = null, platform = process.platform } = {}) {
  const results = [];
  try {
    const readRel = (rel) => { try { return readFileSync(path.resolve(appRoot, rel), "utf8"); } catch { return null; } };
    const listFiles = fsListRustFiles(appRoot);
    assertSuiteSigningPolicy({ config, platform, env, to: "test", readFile: readRel, listFiles });
    assertPlanSigningPolicy({ config, plan, platform, env, readFile: readRel, listFiles });
  } catch (error) {
    if (!(error instanceof SuiteSigningError)) throw error;
    errLog(`right-release test: [${error.code}] ${error.message}`);
    return { exitCode: 1, results };
  }
  const status = new Map();
  const waitsFor = (item) => item.requires ?? [];
  const record = (item, outcome) => { for (const key of new Set([item.name, item.group])) status.set(key, outcome); };
  const firstFailure = () => results.find((r) => r.exitCode !== 0 && r.skipped !== true)?.exitCode ?? (results.some((r) => r.skipped) ? 1 : 0);
  for (const item of plan) {
    const unmet = waitsFor(item).filter((name) => status.has(name) && status.get(name) !== "passed");
    if (unmet.length) {
      const reason = `${[...new Set(unmet)].map((n) => JSON.stringify(n)).join(", ")} did not pass, and ${item.name} needs what it produces`;
      errLog(`right-release test: ${item.name}: skipped: ${reason}`);
      log(JSON.stringify({ event: `${prefix}_suite_skipped`, suite: item.name, reason }));
      results.push({ suite: item.name, exitCode: null, skipped: true, reason, durationMs: 0 });
      record(item, "skipped");
      continue;
    }
    log(JSON.stringify({ event: `${prefix}_suite_started`, suite: item.name }));
    const started = Date.now();
    const invocation = resolveInvocation(item.step, { appRoot, baseEnv: env, extraArgs: item.extraArgs });
    let exitCode; let failure = null;
    try {
      exitCode = await new Promise((resolve, reject) => {
        const target = door(invocation.cmd, invocation.args, { env: invocation.env, stepEnv: item.step.env, cwd: invocation.cwd, exists: existsSync });
        const child = spawnFn(target.command, target.args, { cwd: invocation.cwd, env: target.env ? { ...invocation.env, ...target.env } : invocation.env, stdio: "inherit" });
        child.once("error", (error) => reject(Object.assign(error, { spawnFailure: true })));
        child.once("exit", (code, signal) => {
          if (signal) reject(Object.assign(new Error(`${item.name} stopped by ${signal}`), { cancelled: true }));
          else resolve(code ?? 1);
        });
      });
    } catch (error) {
      if (error?.cancelled) throw error;
      failure = error; exitCode = 1;
      errLog(`right-release test: ${item.name}: ${error?.code ? `[${error.code}] ` : ""}${error?.message ?? error}`);
    }
    const durationMs = Date.now() - started;
    log(JSON.stringify({ event: `${prefix}_suite_completed`, suite: item.name, exitCode, durationMs }));
    results.push({ suite: item.name, exitCode, durationMs, ...(failure ? { error: String(failure.message ?? failure) } : {}) });
    record(item, exitCode === 0 ? "passed" : "failed");
  }
  return { exitCode: results.some((r) => r.skipped !== true && r.exitCode !== 0) || results.some((r) => r.skipped) ? firstFailure() : 0, results };
}

export async function main(argv = process.argv.slice(2)) {
  const opts = parseTestArgs(argv);
  const { config, appRoot } = await loadAppConfig(opts.config);
  if (opts.platform !== undefined) {
    if (opts.platform !== "ios") throw new Error(`--platform ${opts.platform}: only ios has platform UI test journeys; other suites are declared in tests.suites`);
    if (opts.suites.length || opts.runner || opts.passthrough.length) throw new Error("--platform ios runs the declared journeys; it takes no --suite, --runner or arguments");
    const { runDevelopment } = await import("./development.mjs");
    const result = runDevelopment({ root: appRoot, platform: "ios", config, uiTests: true, dryRun: opts.list });
    if (opts.list) console.log(JSON.stringify(result.plan ?? result, null, 2));
    return 0;
  }
  const plan = planTests(config, { suites: opts.suites, runner: opts.runner, passthrough: opts.passthrough, appRoot });
  if (opts.list) {
    const view = plan.map((item) => ({ suite: item.name, ...resolveInvocation(item.step, { appRoot, baseEnv: {}, extraArgs: item.extraArgs }), env: undefined }));
    if (opts.json) console.log(JSON.stringify(view, null, 2));
    else for (const item of view) console.log(`${item.suite}: ${[item.cmd, ...item.args].join(" ")}`);
    return 0;
  }
  const { exitCode } = await runSuites(plan, { appRoot, prefix: eventPrefix(config), config });
  return exitCode;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().then((code) => { process.exitCode = code; }, (error) => {
    console.error(`right-release test: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
}
