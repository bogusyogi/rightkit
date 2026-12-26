#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parse as parseToml } from "smol-toml";
import { NPM_KEYCHAIN_SERVICE, readKeychainToken } from "./publication-gate.mjs";
import { GATE_PACKAGE, gateReleaseGuard } from "./gate-release-admission.mjs";
import { archiveTar } from "./stage-sidecar.mjs";

const REGISTRY = "https://registry.npmjs.org/";
// The workspace of .gate.toml whose `package` step packs @rightkit/release: its output is the only archive the guard admits.
export const RELEASE_PACKAGE_WORKSPACE = "release-package";
const GATE = fileURLToPath(new URL("./bin/rightkit-gate.mjs", import.meta.url));

function fail(message) { throw new Error(message); }

export function fetchVersionDocument(run, name, version) {
  const url = `${REGISTRY}${name.replace("/", "%2f")}/${version}`;
  const r = run("curl", ["-sS", "--max-time", "30", "-H", "cache-control: no-cache", "-H", "pragma: no-cache", "-H", "accept: application/json", "-w", "\n%{http_code}", url], { encoding: "utf8", maxBuffer: 1 << 24 });
  if (r.error || r.status !== 0) return { status: 0, error: `curl ${r.error ? r.error.message : `exited ${r.status}: ${String(r.stderr ?? "").trim()}`}` };
  const text = String(r.stdout ?? "");
  const cut = text.lastIndexOf("\n");
  const status = Number(text.slice(cut + 1).trim());
  if (!Number.isInteger(status) || status === 0) return { status: 0, error: "curl returned no HTTP status" };
  if (status === 200) {
    try { return { status, body: JSON.parse(text.slice(0, cut)) }; } catch (e) { return { status, error: `HTTP 200 with an unreadable body: ${e.message}` }; }
  }
  const all = run("curl", ["-sS", "--max-time", "30", "-H", "cache-control: no-cache", "-H", "pragma: no-cache", "-H", "accept: application/vnd.npm.install-v1+json", `${REGISTRY}${name.replace("/", "%2f")}`], { encoding: "utf8", maxBuffer: 1 << 26 });
  if (!all.error && all.status === 0) {
    try {
      const listed = JSON.parse(String(all.stdout ?? ""))?.versions?.[version];
      if (listed?.dist) return { status: 200, body: listed };
    } catch {  }
  }
  return { status, error: `HTTP ${status}` };
}

/** Whether an install can resolve the version now: npm and pnpm read the package's install list, which npm updates after the version's own page. */
export function installable(run, name, version, tag) {
  const r = run("curl", ["-sS", "--max-time", "30", "-H", "accept: application/vnd.npm.install-v1+json", `${REGISTRY}${name.replace("/", "%2f")}`], { encoding: "utf8", maxBuffer: 1 << 26 });
  try {
    const list = JSON.parse(String(r.stdout ?? "").replace(/\n\d{3}$/, ""));
    return Boolean(list?.versions?.[version]) && (!tag || list["dist-tags"]?.[tag] === version);
  } catch { return false; }
}

export function checkoutStoreDir(repo, readFile = (f) => fs.readFileSync(f, "utf8")) {
  let text;
  try { text = readFile(path.join(repo, "node_modules", ".modules.yaml")); } catch { fail(`${repo}/node_modules/.modules.yaml is missing: install the checkout once so its pnpm store is known`); }
  const m = /"?storeDir"?\s*:\s*"?([^"\r\n]+)"?/.exec(text);
  if (!m) fail(`${repo}/node_modules/.modules.yaml names no storeDir`);
  const storeDir = m[1].trim();
  return /^v\d+$/.test(path.basename(storeDir)) ? path.dirname(storeDir) : storeDir;
}

// An npm dist-tag: a short lowercase word. A tag that reads as a version (`1.2`, `v1`) is refused, as npm refuses it.
const DIST_TAG = /^[a-z][a-z0-9._-]{0,31}$/;
export function assertDistTag(tag) {
  if (typeof tag !== "string" || !DIST_TAG.test(tag) || /^v\d/.test(tag)) fail(`--tag <dist-tag> must be a short lowercase word such as rc or next, received ${JSON.stringify(tag ?? null)}`);
  return tag;
}
/** The dist-tag a version is published under: a pre-release (`1.2.3-rc.1`) must name one, and never `latest`. */
export function distTagFor(version, tag) {
  if (!String(version).includes("-")) return tag;
  if (!tag) fail(`${version} is a pre-release: name its dist-tag with --tag <tag> (for example --tag rc), so \`latest\` keeps pointing at the last full release`);
  if (tag === "latest") fail(`${version} is a pre-release and cannot be published as \`latest\`: give --tag another name (for example --tag rc)`);
  return tag;
}

export function parseArgs(argv) {
  const out = { kind: argv[0], pkg: null, commit: null, repo: process.cwd(), archive: null, tag: null };
  for (let i = 1; i < argv.length; i += 1) {
    if (argv[i] === "--package") out.pkg = argv[++i];
    else if (argv[i] === "--archive") out.archive = path.resolve(argv[++i] ?? fail("--archive <packed .tgz> needs a file"));
    else if (argv[i] === "--commit") out.commit = argv[++i];
    else if (argv[i] === "--repo") out.repo = path.resolve(argv[++i]);
    else if (argv[i] === "--tag") out.tag = assertDistTag(argv[++i]);
    else fail(`unknown option ${argv[i]}`);
  }
  if (out.kind !== "npm") fail("publish-local supports npm; crates publish with publish-local cargo once it lands");
  if (!/^@rightkit\/[a-z0-9-]+$/.test(out.pkg ?? "")) fail("--package @rightkit/<name> is required");
  if (!/^[0-9a-f]{7,40}$/.test(out.commit ?? "")) fail("--commit <sha> is required");
  // Only the gate's stored output proves what a finished archive was built from; any other package is packed here, from the commit.
  if (out.pkg !== GATE_PACKAGE && out.archive) fail(`--archive is only for ${GATE_PACKAGE}: ${out.pkg} is packed here from its commit, so leave --archive out`);
  if (out.pkg === GATE_PACKAGE && !out.archive) fail(`--archive <the .tgz the gate stored> is required for ${GATE_PACKAGE}: it is published as the gate's own stored output and never packed here; \`gate stored <repo> --commit <sha> --to package --workspace ${RELEASE_PACKAGE_WORKSPACE}\` names the folder that holds it`);
  return out;
}

export const accountNpmrc = () => path.join(os.userInfo().homedir, ".npmrc");

export function toolCommand(command, args, platform = process.platform, comspec = process.env.ComSpec || "cmd.exe") {
  if (platform === "win32" && (command === "npm" || command === "pnpm")) return [comspec, ["/d", "/s", "/c", command, ...args]];
  return [command, args];
}

export function publishLocalNpm(argv, { run = (cmd, args, opts) => spawnSync(cmd, args, { ...opts, windowsHide: true }), log = console.log, platform = process.platform, readToken = () => readKeychainToken(run), npmrc = accountNpmrc, exists = fs.existsSync, verifyTries = 60, verifyDelaySeconds = 15, admit = undefined } = {}) {
  const o = parseArgs(argv);
  if (platform !== "darwin" && platform !== "win32") fail(`publish-local npm runs on the Mac (the token is the Keychain item ${NPM_KEYCHAIN_SERVICE}) or Windows (the account's own npm sign-in); this host is ${platform}`);
  const userNpmrc = platform === "win32" ? npmrc() : null;
  if (userNpmrc && !exists(userNpmrc)) fail(`publish-local npm on Windows publishes with this account's npm sign-in, and ${userNpmrc} does not exist: run npm login on this account once`);
  const tool = (command, args, options) => { const [c, a] = toolCommand(command, args, platform); return run(c, a, options); };
  const pause = (seconds) => (platform === "win32" ? Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, seconds * 1000) : run("sleep", [String(seconds)]));
  const git = (args) => {
    const r = run("git", args, { cwd: o.repo, encoding: "utf8", maxBuffer: 1 << 26 });
    if (r.status !== 0) fail(`git ${args.join(" ")} failed: ${String(r.stderr ?? "").trim()}`);
    return String(r.stdout ?? "").trim();
  };
  const commit = git(["rev-parse", "--verify", `${o.commit}^{commit}`]);
  git(["fetch", "-q", "origin", "main"]);
  if (run("git", ["merge-base", "--is-ancestor", commit, "origin/main"], { cwd: o.repo }).status !== 0) fail(`${commit} is not on origin/main: push it first ([skip ci])`);
  const dir = `packages/${o.pkg.slice("@rightkit/".length)}`;
  const manifest = JSON.parse(git(["show", `${commit}:${dir}/package.json`]));
  if (manifest.name !== o.pkg) fail(`${dir}/package.json at ${commit} names ${manifest.name}, not ${o.pkg}`);
  const version = manifest.version;
  const distTag = distTagFor(version, o.tag);

  const already = fetchVersionDocument(run, o.pkg, version);
  if (already.status === 200 && already.body?.version === version) fail(`${o.pkg}@${version} is already on npm; bump the version`);
  if (already.status !== 404) fail(`cannot tell whether ${o.pkg}@${version} is on npm (${already.error ?? `HTTP ${already.status}`}); nothing published`);

  // The gate checks only what is named (Adrian, 22 December 2026). A package with no workspace of its own is covered by the repository's
  // rules, which run beside any name; release-package compiles nothing.
  const listed = Object.entries(parseToml(git(["show", `${commit}:.gate.toml`])).workspace ?? {}).find(([, w]) => w.dir === dir);
  const workspace = listed?.[0] ?? RELEASE_PACKAGE_WORKSPACE;
  log(`publish-local: Class A (${workspace} and the repository's rules) for npm:${o.pkg} on ${commit.slice(0, 12)}`);
  const classA = run(process.execPath, [GATE, "--to", "check", "--workspace", workspace, "--commit", commit], { cwd: o.repo, stdio: ["ignore", "inherit", "inherit"] });
  if (classA.status !== 0) fail(`Class A failed for npm:${o.pkg} on ${commit} (exit ${classA.status}); nothing published`);

  const scratchRoot = ["/Volumes/D/scratch", "D:\\scratch"].find((d) => fs.existsSync(d)) ?? os.tmpdir();
  const work = fs.mkdtempSync(path.join(scratchRoot, "rk-publish-local-"));
  try {
    let tgzFile;
    if (o.archive) {
      if (!fs.existsSync(o.archive)) fail(`--archive ${o.archive} does not exist`);
      tgzFile = path.join(work, path.basename(o.archive));
      fs.copyFileSync(o.archive, tgzFile, fs.constants.COPYFILE_EXCL);
      const inner = run(archiveTar({ platform }), ["-xzOf", path.basename(tgzFile), "package/package.json"], { cwd: work, encoding: "utf8", maxBuffer: 1 << 24 });
      let packedManifest = null;
      try { packedManifest = inner.status === 0 ? JSON.parse(String(inner.stdout ?? "")) : null; } catch { packedManifest = null; }
      if (!packedManifest) fail(`--archive ${o.archive} has no readable package/package.json`);
      if (packedManifest.name !== o.pkg || packedManifest.version !== version) fail(`--archive ${o.archive} is ${packedManifest.name}@${packedManifest.version}, not ${o.pkg}@${version} of ${commit.slice(0, 12)}`);
    } else {
      if (o.pkg === GATE_PACKAGE) fail(`${GATE_PACKAGE} is never packed here: it is published from the gate's stored output (--archive)`);
      const tree = path.join(work, "tree");
      fs.mkdirSync(tree);
      const archive = run("git", ["archive", "--format=tar", commit], { cwd: o.repo, maxBuffer: 1 << 30 });
      if (archive.status !== 0) fail(`git archive ${commit} failed`);
      const tarIn = run(archiveTar({ platform }), ["-x", "-f", "-", "-C", tree], { input: archive.stdout });
      if (tarIn.status !== 0) fail("unpacking the commit's tree failed");
      const install = tool("pnpm", ["install", "--frozen-lockfile", "--offline", "--ignore-scripts", "--ignore-pnpmfile", "--store-dir", checkoutStoreDir(o.repo), "--filter", `${o.pkg}...`], { cwd: tree, encoding: "utf8", maxBuffer: 1 << 28 });
      if (install.status !== 0) fail(`pnpm install (offline, frozen lockfile) for ${o.pkg} failed: ${String(install.stderr || install.stdout || "").trim().split(/\r?\n/).slice(-3).join(" | ")}`);
      const deps = tool("pnpm", ["-r", "--filter", `${o.pkg}^...`, "run", "--if-present", "build"], { cwd: tree, encoding: "utf8", maxBuffer: 1 << 28 });
      if (deps.status !== 0) fail(`building ${o.pkg}'s workspace dependencies failed: ${String(deps.stderr || deps.stdout || "").trim().split(/\r?\n/).slice(-3).join(" | ")}`);
      const pkgDir = path.join(tree, dir);
      const packed = tool("pnpm", ["pack", "--pack-destination", work], { cwd: pkgDir, encoding: "utf8" });
      if (packed.status !== 0) fail(`pnpm pack failed: ${String(packed.stderr ?? packed.stdout ?? "").trim().split(/\r?\n/).slice(-3).join(" | ")}`);
      const tgz = fs.readdirSync(work).find((f) => f.endsWith(".tgz"));
      if (!tgz) fail("pnpm pack wrote no tarball");
      tgzFile = path.join(work, tgz);
    }
    const bytes = fs.readFileSync(tgzFile);
    const sha1 = crypto.createHash("sha1").update(bytes).digest("hex");
    log(`publish-local: ${o.archive ? "given" : "packed"} ${path.basename(tgzFile)} sha1 ${sha1}`);

    let admitted = { required: false };
    try { admitted = gateReleaseGuard({ name: o.pkg, archiveFile: tgzFile, commit, repo: o.repo, workspace: RELEASE_PACKAGE_WORKSPACE, version, ...(admit ? { admit } : {}) }); } catch (error) { fail(error.message); }
    if (admitted.required) {
      // Admission hashed the file before npm reads it: hash it once more, now, so a swap in between is refused.
      const now = crypto.createHash("sha256").update(fs.readFileSync(tgzFile)).digest("hex");
      if (now !== admitted.facts.archiveSha256) fail(`${path.basename(tgzFile)} changed between the gate's admission (sha256 ${admitted.facts.archiveSha256}) and the publish (sha256 ${now}); nothing published`);
      log(`publish-local: admitted ${admitted.facts.storedFile} sha256 ${now}`);
    }
    const publishArgs = ["publish", tgzFile, "--access", "public", "--provenance=false", "--registry", REGISTRY, ...(distTag ? ["--tag", distTag] : [])];
    let pub;
    if (userNpmrc) {
      pub = tool("npm", [...publishArgs, "--userconfig", userNpmrc], { encoding: "utf8" });
      if (pub.status !== 0) fail(`npm publish failed:\n${`${pub.stdout ?? ""}${pub.stderr ?? ""}`.trim()}`);
    } else {
      const token = readToken();
      const userconfig = path.join(work, "npmrc");
      fs.writeFileSync(userconfig, "//registry.npmjs.org/:_authToken=${RIGHTKIT_NPM_TOKEN}\n", { mode: 0o600 });
      const redact = (text) => String(text ?? "").split(token).join("<redacted>");
      pub = tool("npm", [...publishArgs, "--userconfig", userconfig], { encoding: "utf8", env: { ...process.env, RIGHTKIT_NPM_TOKEN: token } });
      if (pub.status !== 0) fail(`npm publish failed:\n${redact(`${pub.stdout ?? ""}${pub.stderr ?? ""}`).trim()}`);
    }

    let shasum = "";
    let last = "no try ran";
    for (let i = 1; i <= verifyTries && !shasum; i += 1) {
      const doc = fetchVersionDocument(run, o.pkg, version);
      if (doc.status === 200 && typeof doc.body?.dist?.shasum === "string" && doc.body.dist.shasum) shasum = doc.body.dist.shasum;
      else {
        last = doc.error ?? `HTTP ${doc.status} without dist.shasum`;
        log(`publish-local: registry try ${i}/${verifyTries} for ${o.pkg}@${version}: ${last}${i < verifyTries ? `; retrying in ${verifyDelaySeconds}s` : ""}`);
        if (i < verifyTries) pause(verifyDelaySeconds);
      }
    }
    if (!shasum) fail(`registry never served ${o.pkg}@${version} after ${verifyTries} tries ${verifyDelaySeconds}s apart (last: ${last}); the publish itself succeeded, so check ${REGISTRY}${o.pkg.replace("/", "%2f")}/${version} before publishing again`);
    if (shasum !== sha1) fail(`registry shasum ${shasum} != packed ${sha1} for ${o.pkg}@${version}`);
    let ready = false;
    for (let i = 1; i <= verifyTries && !ready; i += 1) {
      ready = installable(run, o.pkg, version, distTag);
      if (!ready && i < verifyTries) { log(`publish-local: installs cannot resolve ${o.pkg}@${version} yet; try ${i}/${verifyTries}`); pause(verifyDelaySeconds); }
    }
    if (!ready) fail(`${o.pkg}@${version} is on npm, but installs still cannot resolve it after ${verifyTries} tries: npm's install list is stale. Do not publish it again; wait and check it`);
    log(`publish-local: ${o.pkg}@${version} published${distTag ? ` under dist-tag ${distTag}` : ""} from ${commit.slice(0, 12)}; registry shasum ${shasum} matches`);
    return { name: o.pkg, version, commit, shasum, ...(distTag ? { tag: distTag } : {}) };
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}

if (invokedDirectly(import.meta.url)) {
  try { publishLocalNpm(process.argv.slice(2)); } catch (e) { console.error(`right-release publish-local: ${e.message}`); process.exit(1); }
}
