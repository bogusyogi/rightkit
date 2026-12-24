#!/usr/bin/env node
// The build stamp a payload ships: the app's version, the source commit and the digest of one component's
// git tree. `rightkit-app-cli` (`stamp`) and `rightkit-context-runtime` read it. Run from the app root:
//   node node_modules/@rightkit/release/build-stamp.mjs --component <dir> [--out dist/build-stamp.json]
// A snapshot without git answers from the source identity file instead.
import { createHash } from "node:crypto";
import * as nodeFs from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { SOURCE_IDENTITY_FILE } from "./snapshot-identity.mjs";

const GIT_ID = /^[0-9a-f]{40}$/;

function sourceIdentity({ root, component, fs, run }) {
  const file = path.join(root, SOURCE_IDENTITY_FILE);
  if (fs.existsSync(file)) {
    let parsed;
    try { parsed = JSON.parse(fs.readFileSync(file, "utf8")); } catch (error) { throw new Error(`${SOURCE_IDENTITY_FILE} is not JSON: ${error.message}`); }
    return { commit: parsed?.commit, treeId: parsed?.trees?.[component] };
  }
  const git = (args) => {
    const result = run("git", args, { cwd: root, encoding: "utf8", windowsHide: true });
    if (result.error || result.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${result.error?.message ?? String(result.stderr).trim()}`);
    return String(result.stdout).trim();
  };
  const commit = git(["rev-parse", "HEAD"]);
  return { commit, treeId: git(["rev-parse", `${commit}:${component}`]) };
}

export function writeBuildStamp({ root, component, out = "dist/build-stamp.json", fs = nodeFs, run = spawnSync }) {
  const { version } = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
  const { commit, treeId } = sourceIdentity({ root, component, fs, run });
  if (!/^\d+\.\d+\.\d+$/.test(String(version))) throw new Error(`the version in package.json is not x.y.z: ${JSON.stringify(version)}`);
  if (!GIT_ID.test(String(commit))) throw new Error(`the source commit is not 40 lowercase hex: ${JSON.stringify(commit)}`);
  if (!GIT_ID.test(String(treeId))) throw new Error(`the tree id of ${component} is not 40 lowercase hex: ${JSON.stringify(treeId)}`);
  const stamp = { version, commit, tree_sha256: createHash("sha256").update(treeId).digest("hex") };
  const file = path.join(root, out);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, `${JSON.stringify(stamp, null, 2)}\n`);
  return stamp;
}

const USAGE = "usage: build-stamp.mjs --component <dir> [--out <file>]";

function main(argv) {
  const flags = new Map();
  for (let i = 0; i < argv.length; i += 2) {
    if (!["--component", "--out"].includes(argv[i]) || argv[i + 1] === undefined) throw new Error(USAGE);
    flags.set(argv[i].slice(2), argv[i + 1]);
  }
  if (!flags.has("component")) throw new Error(USAGE);
  const out = flags.get("out") ?? "dist/build-stamp.json";
  const { version, commit } = writeBuildStamp({ root: process.cwd(), component: flags.get("component"), out });
  console.log(`build stamp: ${out} version ${version} commit ${commit.slice(0, 12)}`);
}

if (invokedDirectly(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(`build stamp: ${error.message}`);
    process.exit(1);
  }
}
