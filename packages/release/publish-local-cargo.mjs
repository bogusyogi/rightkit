#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { directCargoPath } from "./managed-cargo.mjs";
import { readGateStored } from "./gate-release-admission.mjs";
import { archiveTar } from "./stage-sidecar.mjs";
import { cargoPackageArgs } from "./local-publish.mjs";

export const CARGO_KEYCHAIN_SERVICE = "cargo-registry:https://github.com/rust-lang/crates.io-index";
const KEYCHAIN_READ_MS = 60_000;
const PUBLISH_CALL_MS = 10 * 60_000;

function fail(message) { throw new Error(message); }

export function parseArgs(argv) {
  const out = { crate: null, commit: null, repo: process.cwd() };
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "--crate") out.crate = argv[++i];
    else if (argv[i] === "--commit") out.commit = argv[++i];
    else if (argv[i] === "--repo") out.repo = path.resolve(argv[++i]);
    else fail(`unknown option ${argv[i]}`);
  }
  if (!/^rightkit-[a-z0-9-]+$/.test(out.crate ?? "")) fail("--crate rightkit-<name> is required");
  if (!/^[0-9a-f]{7,40}$/.test(out.commit ?? "")) fail("--commit <sha> is required");
  return out;
}

// The crate publishes on the gate's own record of its build: `gate stored --to build --workspace <crate>` for the commit must answer
// Class A pass, every required test passed, and the commit's tree. Nothing else is read; a crate the gate did not build is refused.
export function gateBuildProblems(stored, { name, commit, tree }) {
  const problems = [...(stored?.problems ?? [])];
  if (!stored?.ok && !problems.length) problems.push("`gate stored` did not pass");
  if (stored?.reply && stored.reply.tree !== undefined && stored.reply.tree !== tree) problems.push(`\`gate stored\` answered for tree ${stored.reply.tree}, not ${tree}`);
  if (!(stored?.workspaces ?? []).includes(name)) problems.push(`\`gate stored\` lists no workspace ${name}`);
  return problems;
}

export function indexPath(name) {
  const n = name.toLowerCase();
  if (n.length <= 2) return `${n.length}/${n}`;
  if (n.length === 3) return `3/${n[0]}/${n}`;
  return `${n.slice(0, 2)}/${n.slice(2, 4)}/${n}`;
}

// crates.io answers 429 with the time to try again. Nothing was published then, so the same request is safe to repeat.
export function rateLimitWaitMs(text, now = Date.now()) {
  if (!/\b429\b|too many requests/i.test(String(text))) return null;
  const at = Date.parse(/try again after ([^.]+?GMT)/i.exec(String(text))?.[1] ?? "");
  return Number.isFinite(at) ? Math.min(Math.max(0, at - now) + 5_000, RATE_LIMIT_MAX_WAIT_MS) : 60_000;
}
const RATE_LIMIT_MAX_WAIT_MS = 15 * 60_000;
const RATE_LIMIT_WAITS = 4;

const askIndex = (name, fetchImpl) => fetchImpl(`https://index.crates.io/${indexPath(name)}`, { headers: { "cache-control": "no-cache" } });
async function indexEntry(name, version, fetchImpl = fetch, { log = () => {}, sleep = (ms) => new Promise((r) => setTimeout(r, ms)) } = {}) {
  let res = null;
  for (let i = 0; ; i += 1) {
    res = await askIndex(name, fetchImpl);
    if (res.status !== 429 || i >= RATE_LIMIT_WAITS) break;
    log(`publish-local: the crates.io index is rate limited; asking again in 60 s`);
    await sleep(60_000);
  }
  if (res.status === 404) return null;
  if (!res.ok) fail(`crates.io index answered ${res.status} for ${name}`);
  for (const line of (await res.text()).split("\n")) {
    if (!line.trim()) continue;
    const entry = JSON.parse(line);
    if (entry.vers === version) return entry;
  }
  return null;
}

export async function publishLocalCargo(argv, { run = (cmd, args, opts) => spawnSync(cmd, args, { ...opts, windowsHide: true }), log = console.log, fetchImpl = fetch, sleep = (ms) => new Promise((r) => setTimeout(r, ms)), readStored = readGateStored, env = process.env, platform = process.platform } = {}) {
  const o = parseArgs(argv);
  const git = (args) => {
    const r = run("git", args, { cwd: o.repo, encoding: "utf8", maxBuffer: 1 << 26 });
    if (r.status !== 0) fail(`git ${args.join(" ")} failed: ${String(r.stderr ?? "").trim()}`);
    return String(r.stdout ?? "").trim();
  };
  const commit = git(["rev-parse", "--verify", `${o.commit}^{commit}`]);
  git(["fetch", "-q", "origin", "main"]);
  if (run("git", ["merge-base", "--is-ancestor", commit, "origin/main"], { cwd: o.repo }).status !== 0) fail(`${commit} is not on origin/main: push it first ([skip ci])`);
  const dir = `crates/${o.crate}`;
  const manifest = git(["show", `${commit}:${dir}/Cargo.toml`]);
  const name = /^name\s*=\s*"([^"]+)"/m.exec(manifest)?.[1];
  const version = /^version\s*=\s*"([^"]+)"/m.exec(manifest)?.[1];
  if (name !== o.crate || !version) fail(`${dir}/Cargo.toml at ${commit} does not declare package ${o.crate} with a version`);
  if (await indexEntry(name, version, fetchImpl, { log, sleep })) fail(`${name} ${version} is already on crates.io; bump the version`);

  const tree = git(["rev-parse", `${commit}^{tree}`]);
  const stored = readStored({ commit, to: "build", requireOutputs: false, repo: o.repo, workspace: name });
  const problems = gateBuildProblems(stored, { name, commit, tree });
  if (problems.length) fail(`the gate holds no passing build of ${name} ${version} at ${commit} (run \`gate build . --commit ${commit} --workspace ${name}\` first): ${problems.join("; ")}`);
  log(`publish-local: gate build of ${name} ${version} at ${commit.slice(0, 12)} passed (build ${stored.digests?.build_digest?.slice(0, 12)}, tests ${stored.digests?.tests_status})`);
  const pathKey = platform === "win32" ? (Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
  const direct = directCargoPath({ env: { ...env, PATH: env[pathKey] }, platform, gateWrappers: true });
  const cargoEnv = { ...env, [pathKey]: direct.path };

  const work = fs.mkdtempSync(path.join(os.tmpdir(), "rk-publish-local-cargo-"));
  try {
    // The whole commit: crates inherit from the root Cargo.toml, share its Cargo.lock and use its [patch] folders.
    const archive = run("git", ["archive", "--format=tar", commit], { cwd: o.repo, maxBuffer: 1 << 30 });
    if (archive.status !== 0) fail(`git archive ${commit} failed`);
    // Git Bash puts GNU tar first on PATH, and that one reads `C:\…` as a remote host.
    const tar = archiveTar({ platform, env });
    const unpacked = run(tar, ["-x", "-C", work], { input: archive.stdout });
    if (unpacked.status !== 0) fail(`unpacking the commit failed (${tar}): ${String(unpacked.stderr ?? unpacked.error?.message ?? "").trim()}`);
    const manifestPath = path.join(work, dir, "Cargo.toml");
    const targetDir = path.join(work, "package-target");
    // Packing builds the archive as a consumer would, unless the crate's `platforms` leave this host out.
    const packageArgs = cargoPackageArgs(name, true, JSON.parse(git(["show", `${commit}:ci/gate.config.json`])).rust?.[name], platform);
    const pkg = run("cargo", [...packageArgs, "--manifest-path", manifestPath, "--target-dir", targetDir], { encoding: "utf8", env: cargoEnv, cwd: work, maxBuffer: 1 << 28 });
    if (pkg.status !== 0) fail(`cargo package failed: ${String(pkg.stderr ?? "").trim().split(/\r?\n/).slice(-3).join(" | ")}`);
    const crateFile = path.join(targetDir, "package", `${name}-${version}.crate`);
    const sha256 = crypto.createHash("sha256").update(fs.readFileSync(crateFile)).digest("hex");
    log(`publish-local: packaged ${name}-${version}.crate sha256 ${sha256}`);

    const publishEnv = { ...cargoEnv };
    if (platform === "darwin") {
      const read = run("/usr/bin/security", ["find-generic-password", "-s", CARGO_KEYCHAIN_SERVICE, "-w"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: KEYCHAIN_READ_MS });
      const token = read.status === 0 ? String(read.stdout ?? "").trim() : "";
      if (!token) fail(`the crates.io token could not be read from the Keychain item ${CARGO_KEYCHAIN_SERVICE} within ${KEYCHAIN_READ_MS / 1000} s (${read.error?.code === "ETIMEDOUT" ? "waiting for an access approval: allow /usr/bin/security on that item once in Keychain Access" : "missing or refused"})`);
      Object.assign(publishEnv, { CARGO_REGISTRY_TOKEN: token, CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS: "cargo:token" });
    }
    let pub = null;
    for (let i = 0; ; i += 1) {
      // The archive was built above; building it again here would run build scripts beside the token.
      pub = run("cargo", ["publish", "--no-verify", "--locked", "--manifest-path", manifestPath, "--target-dir", targetDir], { encoding: "utf8", env: publishEnv, timeout: PUBLISH_CALL_MS });
      const wait = pub.status === 0 || i >= RATE_LIMIT_WAITS ? null : rateLimitWaitMs(pub.stderr);
      if (wait === null) break;
      log(`publish-local: crates.io is rate limited; publishing again in ${Math.round(wait / 1000)} s`);
      await sleep(wait);
    }
    if (pub.status !== 0) fail(`cargo publish failed${pub.error?.code === "ETIMEDOUT" ? ` (no answer within ${PUBLISH_CALL_MS / 60000} min)` : ""}: ${String(pub.stderr ?? "").trim().split(/\r?\n/).slice(-4).join(" | ")}`);

    let entry = null;
    for (let i = 0; i < 20 && !entry; i += 1) { entry = await indexEntry(name, version, fetchImpl, { log, sleep }); if (!entry) await sleep(15000); }
    if (!entry) fail(`${name} ${version} is not in the crates.io index after 5 minutes`);
    if (entry.cksum !== sha256) fail(`crates.io index checksum ${entry.cksum} != packaged ${sha256} for ${name} ${version}`);
    log(`publish-local: ${name} ${version} published from ${commit.slice(0, 12)}; crates.io checksum ${entry.cksum} matches`);
    return { name, version, commit, sha256 };
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}

if (invokedDirectly(import.meta.url)) {
  publishLocalCargo(process.argv.slice(2)).catch((e) => { console.error(`right-release publish-local cargo: ${e.message}`); process.exit(1); });
}
