// What the independent review of the two halves found (19 Dec 2026), each pinned by a test that fails if it comes back.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { gateAdmissionRecord } from "./gate-release-admission.mjs";
import { HalfRefusal, MIN_GATE_FOR_STORED_APP, RESUME_REFUSED, assertReusableSeal } from "./sign-half.mjs";
import { STORED_APP_NEXT, StoredAppError, assertLinksStayInside, copyAndVerifyStored, selectStoredApp } from "./stored-app-input.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const COMMIT_ENV = ["GATE_COMMIT", "GATE_WORKSPACE", "GATE_LANE", "GATE_HOME", "GATE_TARGET_DIR", "RIGHT_RELEASE_STORED_APP", "RIGHT_RELEASE_COMPILER_TRIPWIRE", "RUSTC_WRAPPER"];
// A real app checkout, as small as one can be: a git repository at one commit whose release config names a mac and a win target.
function app(targets = { mac: { macPackage: {} }, win: { winPackage: {} } }, extra = {}) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-halves-")));
  fs.writeFileSync(path.join(dir, "right-release.config.json"), JSON.stringify({ schema: 1, app: "demo", version: "1.0.0", distribution: { provider: "r2-rightapps" }, targets, ...extra }));
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "demo", version: "1.0.0", private: true }));
  const git = (...args) => { const r = spawnSync("git", ["-c", "user.email=t@example.invalid", "-c", "user.name=t", ...args], { cwd: dir, encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); return r.stdout.trim(); };
  git("init", "-q", "."); git("add", "-A"); git("commit", "-q", "-m", "fixture");
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !COMMIT_ENV.includes(key)));
  // Run one of the package's own scripts in the checkout, the way the CLI starts it, and return what it said.
  const run = (script, args, more = {}) => { const r = spawnSync(process.execPath, [path.join(here, script), ...args], { cwd: dir, env: { ...env, ...more }, encoding: "utf8", timeout: 120000 }); return { status: r.status, said: `${r.stdout}\n${r.stderr}` }; };
  const gateStep = { GATE_COMMIT: git("rev-parse", "HEAD"), GATE_WORKSPACE: "app", GATE_LANE: "build", GATE_HOME: path.join(dir, ".gate-home"), GATE_TARGET_DIR: path.join(dir, ".gate-home", "target") };
  return { dir, run, gateStep, commit: gateStep.GATE_COMMIT, done: () => fs.rmSync(dir, { recursive: true, force: true }) };
}
const DIGEST = "a".repeat(64);
const stored = (files) => ({ ok: true, early: false, problems: [], steps: [{ workspace: "app", step: "build:2", kind: null, folder: "/gate/artifacts/k", files }] });

test("a resumed run never reaches the sign half or the build half: package and build-app both refuse --resume-from, on mac and on win", () => {
  const a = app();
  try {
    for (const platform of ["mac", "win"]) {
      const sign = a.run("build-release.mjs", ["--platform", platform, "--resume-from", "sign"]);
      assert.notEqual(sign.status, 0);
      assert.ok(sign.said.includes(RESUME_REFUSED), `${platform} package: ${sign.said}`);
      const build = a.run("build-release.mjs", ["--build-app", "--platform", platform, "--resume-from", "sign"], a.gateStep);
      assert.notEqual(build.status, 0);
      assert.ok(build.said.includes(RESUME_REFUSED), `${platform} build-app: ${build.said}`);
    }
    assert.match(RESUME_REFUSED, /always starts from the unsigned app the gate stored/);
  } finally { a.done(); }
});

test("the worker run by hand on a split target refuses before any phase, with or without --resume-from, on mac and on win", () => {
  const a = app();
  try {
    for (const args of [["--platform", "win"], ["--platform", "mac"], ["--platform", "win", "--resume-from", "sign"], ["--platform", "mac", "--resume-from", "package"]]) {
      const r = a.run("release.mjs", [...args, "--config", "right-release.config.json"]);
      assert.notEqual(r.status, 0);
      assert.match(r.said, /built by the gate's `right-release build-app` step and signed by `right-release package`, which takes the unsigned app from the gate's store; the worker does not run it by hand/, args.join(" "));
      assert.doesNotMatch(r.said, /signing|notariz/i, "nothing was signed");
    }
  } finally { a.done(); }
});

test("the worker does not trust its receipt: one written for another commit is refused before anything is restored or signed", () => {
  const a = app();
  try {
    const receipt = path.join(a.dir, "..", `${path.basename(a.dir)}-receipt.json`);
    fs.writeFileSync(receipt, JSON.stringify({ schema: "rightkit.stored-app-input/1", commit: "b".repeat(40), workspace: "app", step: "build:2", workDir: path.join(a.dir, "nowhere"), expected: {} }));
    try {
      const r = a.run("release.mjs", ["--platform", "win", "--config", "right-release.config.json"], { RIGHT_RELEASE_STORED_APP: receipt });
      assert.notEqual(r.status, 0);
      assert.ok(r.said.includes(`the stored unsigned app cannot be read (the receipt is for ${"b".repeat(40)}, not this checkout's commit ${a.commit})`), r.said);
    } finally { fs.rmSync(receipt, { force: true }); }
  } finally { a.done(); }
});

test("build-app runs only as a gate step and only for a target the standard builds; package refuses inside a gate step", () => {
  const a = app();
  const plain = app({ mac: {}, win: {} });
  try {
    for (const platform of ["mac", "win"]) {
      const outside = a.run("build-release.mjs", ["--build-app", "--platform", platform]);
      assert.notEqual(outside.status, 0);
      assert.match(outside.said, /right-release build-app runs only as a gate step/);
      const inside = a.run("build-release.mjs", ["--platform", platform], a.gateStep);
      assert.notEqual(inside.status, 0);
      assert.match(inside.said, /right-release package no longer runs inside the gate: it signs what the gate stored and compiles nothing/, platform);
      const unknown = plain.run("build-release.mjs", ["--build-app", "--platform", platform], plain.gateStep);
      assert.notEqual(unknown.status, 0);
      assert.match(unknown.said, /right-release build-app builds a mac or win target the standard knows: a Tauri recipe .* or an assembled app/, platform);
    }
  } finally { a.done(); plain.done(); }
});

test("package refuses up front when a mac or win target is not gate-built (commit-only admission is retired)", () => {
  const plain = app({ mac: {}, win: {} });
  try {
    for (const platform of ["mac", "win"]) {
      const r = plain.run("build-release.mjs", ["--platform", platform]);
      assert.notEqual(r.status, 0);
      assert.match(r.said, new RegExp(`signs the ${platform} app the gate built and stored`), platform);
      assert.match(r.said, /no longer admitted on its commit alone/, platform);
    }
  } finally { plain.done(); }
});

test("a stored link that leaves the app is refused; one that stays inside is taken", () => {
  const base = { "app/unsigned-app.json": DIGEST, "app/X.app/Contents/MacOS/x": DIGEST };
  assert.equal(selectStoredApp(stored({ ...base, "app/X.app/Contents/Frameworks/F.framework/Versions/Current": "link to A" }), { commit: "c" }).step, "build:2");
  for (const target of ["/etc/hosts", "../../../../../outside", "../../../../../../etc", "C:\\Windows"]) {
    assert.throws(() => selectStoredApp(stored({ ...base, "app/X.app/Contents/Frameworks/escape": `link to ${target}` }), { commit: "c" }),
      (error) => error instanceof StoredAppError && /keeps a link that leaves the app/.test(error.message), target);
  }
});

test("with no stored unsigned app the refusal names the gate version that stores one", () => {
  assert.equal(MIN_GATE_FOR_STORED_APP, "0.6.7");
  assert.match(STORED_APP_NEXT, /gate 0\.6\.7 or later/);
  assert.throws(() => selectStoredApp(stored({ "release/app.exe": DIGEST }), { commit: "c" }), (error) => /gate 0\.6\.7 or later/.test(error.message));
});

test("a commit the gate passed without storing the app gets no admission record; a stored file gets a producer record", () => {
  const reply = { ok: true, entries: [], workspaces: ["app"], digests: {}, reply: { to: "build", workspaces: { app: { stored: [], not_stored: [] } } } };
  assert.equal(gateAdmissionRecord({ commit: "c".repeat(40), stored: reply, to: "compile", allowEmptyOutputs: true }), null);
  const withFile = { ...reply, entries: [{ workspace: "app", step: "build:2", rel: "app/unsigned-app.json", digest: DIGEST }] };
  assert.equal(gateAdmissionRecord({ commit: "c".repeat(40), stored: withFile, to: "compile", allowEmptyOutputs: true })?.binding, "producer");
});

test("a stored link is judged by where it really ends: through another link and out of the app is refused", () => {
  const workDir = path.resolve("/work");
  const copy = path.join(workDir, "app");
  // The file system of the verified copy, as real paths: `up` is a link to the app folder itself; everything else is where it is.
  const real = (links, missing = []) => (file) => {
    const rel = path.relative(workDir, file).replaceAll("\\", "/");
    if (missing.includes(rel)) throw Object.assign(new Error("gone"), { code: "ENOENT" });
    return rel in links ? path.resolve(workDir, links[rel]) : file;
  };
  const framework = { "app/unsigned-app.json": DIGEST, "app/F.framework/Versions/Current": "link to A", "app/F.framework/F": "link to Versions/Current/F" };
  assert.doesNotThrow(() => assertLinksStayInside(framework, { workDir, copy, resolve: real({ "app/F.framework/Versions/Current": "app/F.framework/Versions/A" }) }), "a framework's link through a link stays inside");
  // up -> . and esc -> up/.. both read as inside by their text (selectStoredApp takes them); followed, esc is the folder above the app.
  const escape = { ...framework, "app/up": "link to .", "app/esc": "link to up/.." };
  assert.equal(selectStoredApp(stored(escape), { commit: "c" }).step, "build:2");
  assert.throws(() => assertLinksStayInside(escape, { workDir, copy, resolve: real({ "app/F.framework/Versions/Current": "app/F.framework/Versions/A", "app/up": "app" }) }),
    (error) => error instanceof StoredAppError && /app\/esc leads outside the app/.test(error.message));
  // A link whose end does not exist is judged by the last folder that does: inside stays, outside is refused.
  assert.doesNotThrow(() => assertLinksStayInside({ "app/X.app/Contents/link": "link to Versions/A/Demo" }, { workDir, copy, resolve: real({}, ["app/X.app/Contents/Versions"]) }));
  assert.throws(() => assertLinksStayInside({ "app/up": "link to .", "app/esc": "link to up/../missing/x" }, { workDir, copy, resolve: real({ "app/up": "app" }, ["missing"]) }),
    (error) => /app\/esc leads outside the app/.test(error.message));
  // The copy `right-release package` makes is checked the same way, with the real file system, before it is handed on: a stored app whose
  // files all match the gate's reply but whose link `esc` goes through `up` and out is refused.
  const top = path.join(workDir, "app");
  const kinds = { "unsigned-app.json": "file", up: "link", esc: "link" };
  const entry = (name) => ({ name, isSymbolicLink: () => kinds[name] === "link", isDirectory: () => false, isFile: () => kinds[name] === "file" });
  const fsImpl = {
    existsSync: () => true, rmSync: () => {}, mkdirSync: () => {}, cpSync: () => {},
    lstatSync: () => ({ isDirectory: () => true, isSymbolicLink: () => false }),
    readdirSync: () => Object.keys(kinds).map(entry),
    readlinkSync: (file) => (path.basename(file) === "up" ? "." : "up/.."),
    readFileSync: () => Buffer.from("{}"),
    realpathSync: (file) => (file === path.join(top, "up") ? top : file),
  };
  const sha = createHash("sha256").update("{}").digest("hex");
  assert.throws(() => copyAndVerifyStored({ folder: "/gate/artifacts/k", files: { "app/unsigned-app.json": sha, "app/up": "link to .", "app/esc": "link to up/.." } }, { workDir, fsImpl }),
    (error) => error instanceof StoredAppError && /app\/esc leads outside the app/.test(error.message));
  assert.equal(copyAndVerifyStored({ folder: "/gate/artifacts/k", files: { "app/unsigned-app.json": sha, "app/up": "link to .", "app/esc": "link to up" } }, { workDir, fsImpl: { ...fsImpl, readlinkSync: (file) => (path.basename(file) === "up" ? "." : "up") } }), top);
});

test("the sign half reuses only a seal bound to the gate's stored files", () => {
  assert.doesNotThrow(() => assertReusableSeal({ gateAdmission: { binding: "producer" } }, "/releases/r1"));
  for (const manifest of [{ gateAdmission: { binding: "commit-qualified" } }, { gateAdmission: null }, {}]) {
    assert.throws(() => assertReusableSeal(manifest, "/releases/r1"), (error) => error instanceof HalfRefusal && /\/releases\/r1 was not made from the gate's stored app/.test(error.message));
  }
});
