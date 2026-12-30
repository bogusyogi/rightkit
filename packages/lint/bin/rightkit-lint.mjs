#!/usr/bin/env node
// rightkit-lint: check a repository against the RightKit lint rule set, or write the missing entries.
//
//   rightkit-lint check [--root <dir>] [--tier compile|release] [--json]
//   rightkit-lint apply [--root <dir>]
//   rightkit-lint rules
//   rightkit-lint comments <check|list|strip|verify|count> [paths...] [--update] [--root <dir>]
//   rightkit-lint docs <check|report> [--update] [--root <dir>]
//   rightkit-lint duplicates [--root <dir>] [--workspace <dir>] [--crate-prefix <p>] [--transitive]
//   rightkit-lint admission [--root <dir>] [--json]
//   rightkit-lint deadcode check [--root <dir>] [--baseline <file>]
//   rightkit-lint web-logic [--root <dir>]
//
// admission checks every crate and npm package against its rightkit-ownership.json, the one admission
// source; manifest rightkit metadata is optional and never admits a unit (W1 blocker 1, 7 December 2026).
//
// check exits 0 when nothing is refused, 1 when something is, 64 on usage errors.
// At --tier compile (the default) an entry the app lists under `adopting` is reported
// and does not refuse; at --tier release everything refuses: an app that is not
// clean does not qualify or release.

import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CliError, usageError } from "../lib/cli-error.mjs";
import { runComments } from "../lib/comments.mjs";
import { runDocs } from "../lib/docs.mjs";
import { runDeadcode } from "../lib/deadcode.mjs";

const USAGE =
  "usage: rightkit-lint check [--root <dir>] [--tier compile|release] [--json] | apply [--root <dir>] | rules | comments <check|list|strip|verify|count> [paths...] [--update] [--root <dir>] | docs <check|report> [--update] [--root <dir>] | deadcode check [--root <dir>] [--baseline <file>] | admission [--root <dir>] [--json] | web-logic [--root <dir>] | duplicates [--root <dir>] [--workspace <dir>] [--crate-prefix <p>] [--transitive]";

function parseSub(argv) {
  const [command, ...rest] = argv;
  const options = { command, paths: [], update: false, root: process.cwd() };
  for (let i = 0; i < rest.length; i++) {
    const arg = rest[i];
    if (arg === "--root") {
      if (rest[i + 1] === undefined) return null;
      options.root = path.resolve(rest[++i]);
    } else if (arg === "--baseline") {
      if (rest[i + 1] === undefined) return null;
      options.baseline = rest[++i];
    } else if (arg === "--update") options.update = true;
    else if (arg.startsWith("--")) return null;
    else options.paths.push(arg);
  }
  return command ? options : null;
}

function runSub(group, argv) {
  const options = parseSub(argv);
  if (!options) throw usageError(USAGE);
  if (options.baseline !== undefined && group !== "deadcode") throw usageError(USAGE);
  const run = { comments: runComments, docs: runDocs, deadcode: runDeadcode }[group];
  const report = run(options.command, options);
  return report.flush(process.stdout, process.stderr);
}

function parse(argv) {
  const [command, ...rest] = argv;
  const options = { command, root: process.cwd(), tier: "compile", json: false };
  for (let i = 0; i < rest.length; i++) {
    const arg = rest[i];
    if (arg === "--root") options.root = path.resolve(rest[++i] ?? "");
    else if (arg === "--tier") options.tier = rest[++i];
    else if (arg === "--json") options.json = true;
    else return null;
  }
  if (!["check", "apply", "rules"].includes(command)) return null;
  if (!["compile", "release"].includes(options.tier)) return null;
  return options;
}

function describe(finding) {
  const where = finding.line ? `${finding.file}:${finding.line}` : finding.file;
  const what =
    finding.kind === "lint-missing" ? `missing ${finding.group}::${finding.name} = "${finding.level}"`
    : finding.kind === "lint-too-loose" ? `${finding.group}::${finding.name} is "${finding.have}", needs "${finding.level}"`
    : finding.kind === "clippy-key" ? `clippy.toml ${finding.entry} must be ${JSON.stringify(finding.want)}`
    : finding.kind === "clippy-banned-method" ? `clippy.toml disallowed-methods lacks ${finding.entry}`
    : finding.kind === "clippy-config-missing" ? "no clippy.toml"
    : finding.kind === "waiver" ? "lint waiver"
    : `${finding.kind}: ${finding.entry}`;
  const tag = finding.adopting ? " [adopting]" : "";
  return `${where}: ${what}${tag}${finding.message ? `\n    ${finding.message}` : ""}`;
}

async function runAdmission(argv) {
  let root = process.cwd();
  let json = false;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--root" && argv[i + 1] !== undefined) root = path.resolve(argv[++i]);
    else if (argv[i] === "--json") json = true;
    else {
      process.stderr.write(`${USAGE}\n`);
      return 64;
    }
  }
  const { checkAdmission } = await import("../lib/admission.mjs");
  const result = checkAdmission(root);
  if (json) {
    process.stdout.write(`${JSON.stringify({ units: result.units.length, findings: result.findings }, null, 2)}\n`);
  } else {
    for (const finding of result.findings) process.stdout.write(`${finding.file}: ${finding.kind}: ${finding.message}\n`);
    process.stdout.write(`rightkit-lint admission: ${result.units.length} unit(s); ${result.findings.length} finding(s)\n`);
  }
  return result.findings.length ? 1 : 0;
}

async function runWebLogic(argv) {
  if (argv.length !== 0 && !(argv.length === 2 && argv[0] === "--root")) throw usageError(USAGE);
  const { checkWebLogic } = await import("../lib/web-logic.mjs");
  const { findings, unused } = checkWebLogic(argv.length ? path.resolve(argv[1]) : process.cwd());
  for (const f of findings) process.stdout.write(`${f.file}:${f.line}: ${f.rule} belongs in Rust or in a named loader\n`);
  for (const u of unused) process.stdout.write(`${u.file}: the ${u.rule} allowance is unused; remove it\n`);
  process.stdout.write(`rightkit-lint web-logic: ${findings.length} finding(s), ${unused.length} unused allowance(s)\n`);
  return findings.length || unused.length ? 1 : 0;
}

function runDuplicates(argv) {
  const script = fileURLToPath(new URL("../lib/duplicate-sweep.py", import.meta.url));
  const python = process.platform === "win32" ? "python" : "python3";
  const result = spawnSync(python, [script, ...argv], { stdio: "inherit" });
  if (result.error) throw new Error(`cannot run ${python}: ${result.error.message}`);
  return result.status ?? 2;
}

async function main() {
  const argv = process.argv.slice(2);
  if (argv[0] === "duplicates") return runDuplicates(argv.slice(1));
  if (argv[0] === "comments" || argv[0] === "docs" || argv[0] === "deadcode") return runSub(argv[0], argv.slice(1));
  if (argv[0] === "web-logic") return runWebLogic(argv.slice(1));
  if (argv[0] === "admission") return runAdmission(argv.slice(1));
  const options = parse(argv);
  if (!options) {
    process.stderr.write(`${USAGE}\n`);
    return 64;
  }
  const { apply, check, loadConfig, loadRules } = await import("../lib/rust.mjs");
  const rules = loadRules();
  if (options.command === "rules") {
    process.stdout.write(`${JSON.stringify(rules, null, 2)}\n`);
    return 0;
  }
  const config = loadConfig(options.root);
  if (options.command === "apply") {
    const { written, manual } = apply(options.root, { rules, config });
    for (const file of written) process.stdout.write(`wrote ${file}\n`);
    for (const finding of manual) process.stdout.write(`by hand: ${describe(finding)}\n`);
    return 0;
  }
  const result = check(options.root, { rules, config });
  const refused = result.findings.filter((f) => options.tier === "release" || !f.adopting);
  if (options.json) {
    process.stdout.write(`${JSON.stringify({ rulesVersion: rules.version, tier: options.tier, ...result, refused: refused.length }, null, 2)}\n`);
  } else {
    for (const finding of result.findings) process.stdout.write(`${describe(finding)}\n`);
    const counts = {};
    for (const finding of result.findings) counts[finding.kind] = (counts[finding.kind] ?? 0) + 1;
    process.stdout.write(`rightkit-lint: ${result.workspaces.length} Cargo workspace(s); ${result.findings.length} finding(s), ${refused.length} refused at ${options.tier}${result.findings.length ? `: ${JSON.stringify(counts)}` : ""}\n`);
  }
  return refused.length ? 1 : 0;
}

try {
  process.exitCode = await main();
} catch (error) {
  process.stderr.write(error instanceof CliError && error.exitCode === 64 ? `${error.message}\n` : `rightkit-lint: ${error.message}\n`);
  process.exitCode = error instanceof CliError ? error.exitCode : 2;
}
