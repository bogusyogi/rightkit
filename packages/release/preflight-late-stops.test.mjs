import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { cargoIndexVersionState } from "./cargo-registry-readback.mjs";
import { collectReleasePreflight } from "./preflight.mjs";
import { checkPins, diskAgainstLastRelease, exactPins, lastSealedBytes, lateStopChecks, missingTools, storePrefix } from "./preflight-late-stops.mjs";

const MB = 1024 * 1024;
const RC38 = "0.6.120-rc.38";

function appFixture(t, { packageJson = null, cargoToml = null, qa = false } = {}) {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-late-stops-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  if (packageJson !== null) writeFileSync(path.join(root, "package.json"), packageJson);
  if (cargoToml !== null) writeFileSync(path.join(root, "Cargo.toml"), cargoToml);
  if (qa) mkdirSync(path.join(root, "qa"));
  return root;
}

// The HTTP boundary, with made-up answers: the npm registry, the crate index, the store's signed list and the token check.
function standIn({ npm = 404, crateIndex = null, store = 403, down = false, calls = [] } = {}) {
  return async (url) => {
    calls.push(url);
    if (down) throw new TypeError("fetch failed");
    if (url.startsWith("https://registry.npmjs.org/")) return new Response("{}", { status: npm });
    if (url.startsWith("https://index.crates.io/")) return new Response(crateIndex ?? "", { status: crateIndex === null ? 404 : 200 });
    if (url.includes(".r2.cloudflarestorage.com/")) return new Response("<Error><Code>AccessDenied</Code></Error>", { status: store });
    if (url.startsWith("https://api.cloudflare.com/")) {
      return new Response(JSON.stringify({ success: true, result: { id: "stand-in-key", status: "active" } }), { status: 200, headers: { "content-type": "application/json" } });
    }
    return new Response("", { status: 404 });
  };
}

const agentDown = () => ({ running: false, code: "MAC_SIGNING_AGENT_CONNECTION" });
// The signing session is stand-in too: this run never reads the real session of the machine.
const quiet = { resolveToken: () => "stand-in-token", porcelain: () => "", onPath: () => true, signingSession: () => ({ guiRunner: true, reason: "stand-in SSH session" }) };

test("exact pins: package.json pins written as one version, the release tool among them", () => {
  const pins = exactPins({ packageJson: JSON.stringify({ dependencies: { "@rightkit/release": RC38, react: "^18.0.0" }, devDependencies: { left: "1.2.3" } }) });
  assert.deepEqual(pins.map((pin) => `${pin.name}@${pin.version}`), [`@rightkit/release@${RC38}`, "left@1.2.3"]);
});

test("exact pins: Cargo pins are \"=x\" in dependency tables only, inline and table forms; a bare version is a caret requirement, not a pin", () => {
  const cargo = [
    "[package]", 'version = "0.1.0"', "[dependencies]", 'rightkit-fs = "=0.5.4"', 'serde = { version = "=1.0.1", features = ["derive"] }',
    'tokio = "1"', 'bare = "0.9.0"', "[dependencies.rightkit-hotkeys]", 'version = "=0.1.9"', "[build-dependencies]", 'cc = "=1.2.3" # build', "",
  ].join("\n");
  assert.deepEqual(exactPins({ cargoToml: cargo }).map((pin) => `${pin.name}@${pin.version}`), ["rightkit-fs@0.5.4", "serde@1.0.1", "rightkit-hotkeys@0.1.9", "cc@1.2.3"]);
});

test("the lock files' direct versions: a pin the lock contradicts is named, a yanked locked version is a warning, a missing one a failure", async (t) => {
  const root = appFixture(t, {
    packageJson: JSON.stringify({ dependencies: { "@rightkit/release": RC38 } }),
    cargoToml: '[dependencies]\nserde = "1"\nfs = { version = "=0.5.4" }\n',
  });
  writeFileSync(path.join(root, "pnpm-lock.yaml"), [
    "lockfileVersion: '9.0'", "importers:", "  .:", "    dependencies:", "      '@rightkit/release':", "        specifier: 0.6.120-rc.38",
    "        version: 0.6.120-rc.31", "packages:", "",
  ].join("\n"));
  writeFileSync(path.join(root, "Cargo.lock"), [
    "version = 4", "", "[[package]]", 'name = "serde"', 'version = "1.0.200"', 'source = "registry+https://github.com/rust-lang/crates.io-index"', "",
    "[[package]]", 'name = "fs"', 'version = "0.5.4"', 'source = "registry+https://github.com/rust-lang/crates.io-index"', "",
    "[[package]]", 'name = "app"', 'version = "0.1.0"', "",
  ].join("\n"));
  const index = (name) => (name === "serde" ? '{"name":"serde","vers":"1.0.200","yanked":true}\n' : '{"name":"fs","vers":"0.5.4","yanked":false}\n');
  const fetchImpl = async (url) => {
    if (url.startsWith("https://index.crates.io/")) return new Response(index(url.split("/").at(-1)), { status: 200 });
    if (url.startsWith("https://registry.npmjs.org/")) return new Response("{}", { status: 200 });
    return new Response("", { status: 404 });
  };
  const checks = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "win", deps: { ...quiet, fetchImpl } });
  const pins = checks.find((check) => check.name === "pins");
  assert.equal(pins.status, "fail");
  assert.match(pins.detail, /@rightkit\/release is pinned 0\.6\.120-rc\.38 in package\.json but pnpm-lock\.yaml has 0\.6\.120-rc\.31/);
  assert.doesNotMatch(pins.detail, /serde/, "a yanked version is a warning, not a failure");
});

test("a yanked version in the lock file is a warning, and a version no registry has fails", async (t) => {
  const root = appFixture(t, { cargoToml: '[dependencies]\nserde = "1"\n' });
  writeFileSync(path.join(root, "Cargo.lock"), '[[package]]\nname = "serde"\nversion = "1.0.200"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n');
  const fetchImpl = async () => new Response('{"name":"serde","vers":"1.0.200","yanked":true}\n', { status: 200 });
  const pins = (await lateStopChecks({ appRoot: root, repoRoot: root, platform: "win", deps: { ...quiet, fetchImpl } })).find((check) => check.name === "pins");
  assert.equal(pins.status, "warn");
  assert.match(pins.detail, /serde@1\.0\.200 \(Cargo\.lock\): yanked/);
});

test("the checkout's own gate records are not named: the AGENTS.md the workspace generates and Legion's state are the gate's own list", async (t) => {
  const root = appFixture(t);
  const checks = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "win", deps: { ...quiet, porcelain: () => " M AGENTS.md\0?? .legion/x.json\0?? src/new.rs\0" } });
  const checkout = checks.find((check) => check.name === "checkout");
  assert.equal(checkout.status, "fail");
  assert.match(checkout.detail, /^1 untracked or changed file\(s\): src\/new\.rs$/);
});

test("in an Aqua session that signs in place, the signing agent is not asked; in a session that signs through it, a down agent fails", async (t) => {
  const root = appFixture(t);
  let asked = 0;
  const agent = () => { asked += 1; return agentDown(); };
  const aqua = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "mac", deps: { ...quiet, fetchImpl: standIn({}), signingSession: () => ({ guiRunner: false, reason: "Aqua security session" }), signingAgent: agent } });
  assert.equal(aqua.find((check) => check.name === "signing-agent").status, "ok");
  assert.equal(asked, 0);
  const ssh = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "mac", deps: { ...quiet, fetchImpl: standIn({}), signingAgent: agent } });
  assert.equal(ssh.find((check) => check.name === "signing-agent").status, "fail");
  assert.equal(asked, 1);
});

test("a question that does not answer within its limit is not checked, and the others still answer", async (t) => {
  const root = appFixture(t, { packageJson: JSON.stringify({ dependencies: { "@rightkit/release": RC38 } }) });
  const hang = () => new Promise(() => {});
  const checks = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "win", deps: { ...quiet, limitMs: 50, fetchImpl: hang } });
  assert.equal(checks.find((check) => check.name === "pins").status, "warn");
  assert.match(checks.find((check) => check.name === "pins").detail, /not checked, no answer within/);
  assert.equal(checks.find((check) => check.name === "tools").status, "ok");
});

test("the crate index says live, yanked or missing for one version", () => {
  const index = '{"name":"a","vers":"1.0.0","yanked":false}\n{"name":"a","vers":"1.0.1","yanked":true}\n';
  assert.equal(cargoIndexVersionState(index, "1.0.0"), "live");
  assert.equal(cargoIndexVersionState(index, "1.0.1"), "yanked");
  assert.equal(cargoIndexVersionState(index, "2.0.0"), "missing");
});

test("a pin read that gets no answer is not checked, never live", async () => {
  const answer = await checkPins([{ ecosystem: "npm", file: "package.json", name: "left", version: "1.2.3" }], async () => { throw new TypeError("fetch failed"); });
  assert.equal(answer.live.length, 0);
  assert.equal(answer.unknown.length, 1);
});

test("the registries, the store and the signing agent are asked through collectReleasePreflight, and their refusals are named with their reasons", async (t) => {
  const root = appFixture(t, { packageJson: JSON.stringify({ dependencies: { "@rightkit/release": RC38 } }), qa: true });
  const calls = [];
  const checks = await collectReleasePreflight({
    config: { app: "demo", version: "0.1.194", qa: {} }, appRoot: root, repoRoot: root, platform: "mac", publishing: true,
    lateStopDeps: { ...quiet, fetchImpl: standIn({ npm: 404, store: 403, calls }), signingAgent: agentDown },
  });
  const byName = Object.fromEntries(checks.map((check) => [check.name, check]));
  assert.equal(byName.pins.status, "fail");
  assert.match(byName.pins.detail, new RegExp(`@rightkit/release@${RC38.replace(/\./g, "\\.")} \\(package\\.json\\): no registry has it`));
  assert.equal(byName["upload-key"].status, "fail");
  assert.match(byName["upload-key"].detail, /HTTP 403/);
  assert.equal(byName["signing-agent"].status, "fail");
  assert.match(byName["signing-agent"].detail, /MAC_SIGNING_AGENT_CONNECTION/);
  assert.ok(calls.some((url) => url === `https://registry.npmjs.org/${encodeURIComponent("@rightkit/release")}/${RC38}`), "the npm GET is the one asked");
  assert.ok(calls.some((url) => decodeURIComponent(url).includes(storePrefix("demo", "mac"))), "the store list is of the app's own prefix");
});

test("when no registry, store or agent answers, each is a warning naming what was not checked, never a pass", async (t) => {
  const root = appFixture(t, { packageJson: JSON.stringify({ dependencies: { "@rightkit/release": RC38 } }), qa: true });
  const checks = await collectReleasePreflight({
    config: { app: "demo", version: "0.1.194", qa: {} }, appRoot: root, repoRoot: root, platform: "mac", publishing: true,
    lateStopDeps: { ...quiet, fetchImpl: standIn({ down: true }), signingAgent: () => { throw new Error("no agent socket"); } },
  });
  const byName = Object.fromEntries(checks.map((check) => [check.name, check]));
  assert.equal(byName.pins.status, "warn");
  assert.match(byName.pins.detail, /not checked, no answer from the registry/);
  assert.equal(byName["upload-key"].status, "warn");
  assert.match(byName["upload-key"].detail, /not checked, no answer from the store/);
  assert.equal(byName["signing-agent"].status, "warn");
  assert.match(byName["signing-agent"].detail, /not checked/);
  assert.ok(!checks.some((check) => check.status === "ok" && ["pins", "upload-key", "signing-agent"].includes(check.name)));
});

test("a dry run and a sign-only preflight ask nothing of the registries, the store or the agent", async (t) => {
  const root = appFixture(t, { packageJson: JSON.stringify({ dependencies: { "@rightkit/release": RC38 } }) });
  for (const options of [{ dryRun: true }, { signOnly: true }]) {
    const calls = [];
    const checks = await collectReleasePreflight({
      config: { app: "demo", version: "0.1.194" }, appRoot: root, repoRoot: root, platform: "mac", ...options,
      lateStopDeps: { ...quiet, fetchImpl: standIn({ calls }), signingAgent: agentDown },
    });
    assert.equal(calls.length, 0);
    assert.equal(checks.some((check) => ["pins", "upload-key", "signing-agent", "checkout", "qa"].includes(check.name)), false);
  }
});

test("free disk is compared with the size of the last sealed release of the app, at twice its size", (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-late-stops-sealed-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "App-0.1.0-abc", "mac"), { recursive: true });
  writeFileSync(path.join(root, "App-0.1.0-abc", "mac", "App.dmg"), Buffer.alloc(3 * MB));
  assert.equal(lastSealedBytes({ sealedDir: root, app: "App" }), 3 * MB);
  assert.equal(lastSealedBytes({ sealedDir: root, app: "Other" }), null);
  assert.equal(diskAgainstLastRelease({ freeGb: 0.000001, lastBytes: 3 * MB }).status, "fail");
  assert.equal(diskAgainstLastRelease({ freeGb: 1, lastBytes: 3 * MB }).status, "ok");
  assert.equal(diskAgainstLastRelease({ freeGb: null, lastBytes: 3 * MB }).status, "warn");
});

test("the tools a release runs by name are named when one is missing", () => {
  assert.deepEqual(missingTools("mac", (tool) => tool !== "hdiutil"), ["hdiutil"]);
  assert.deepEqual(missingTools("win", () => true), []);
});

test("untracked or changed files in the checkout are named before the release starts", async (t) => {
  const root = appFixture(t);
  const dirty = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "win", deps: { ...quiet, porcelain: () => " M src/a.rs\0?? new.txt\0" } });
  const checkout = dirty.find((check) => check.name === "checkout");
  assert.equal(checkout.status, "fail");
  assert.match(checkout.detail, /src\/a\.rs, new\.txt/);
  const clean = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "win", deps: { ...quiet, porcelain: () => "" } });
  assert.equal(clean.find((check) => check.name === "checkout").status, "ok");
});

test("a missing qa part in the release config is blocked, not a stop", async (t) => {
  const root = appFixture(t);
  const none = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "win", config: {}, deps: quiet });
  const qa = none.find((check) => check.name === "qa");
  assert.equal(qa.status, "warn");
  assert.match(qa.detail, /blocked, not a stop/);
  const present = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "win", config: { qa: {} }, deps: quiet });
  assert.equal(present.find((check) => check.name === "qa").status, "ok");
});

test("the other system's commit is asked in preflight with the publication's own check: another commit fails, no metadata is a warning", async (t) => {
  const root = appFixture(t);
  const COMMIT_MINE = "a".repeat(40);
  const COMMIT_OTHER = "b".repeat(40);
  const stored = (headers) => async (url, init = {}) => {
    if (init.method === "HEAD") return new Response(null, { status: 200, headers });
    if (url.includes("list-type=2")) return new Response("<ListBucketResult><Contents><Key>demo/installers/windows/versions/0.1.194/demo-setup.exe</Key></Contents></ListBucketResult>", { status: 200 });
    if (url.startsWith("https://api.cloudflare.com/")) return new Response(JSON.stringify({ success: true, result: { id: "stand-in-key", status: "active" } }), { status: 200, headers: { "content-type": "application/json" } });
    return new Response("", { status: 404 });
  };
  const run = (headers) => lateStopChecks({ appRoot: root, repoRoot: root, platform: "mac", app: "demo", config: { app: "demo", version: "0.1.194", qa: {} }, commit: COMMIT_MINE, publishing: true,
    deps: { ...quiet, fetchImpl: stored(headers), signingSession: () => ({ guiRunner: false, reason: "Aqua" }) } });
  const other = (await run({ "x-amz-meta-commit": COMMIT_OTHER })).find((check) => check.name === "other-system-commit");
  assert.equal(other.status, "fail");
  assert.match(other.detail, new RegExp(`${COMMIT_OTHER}.*${COMMIT_MINE}|${COMMIT_MINE}.*${COMMIT_OTHER}`));
  const older = (await run({})).find((check) => check.name === "other-system-commit");
  assert.equal(older.status, "warn");
  assert.match(older.detail, /not checked/);
});

test("a build-only run reads no token and asks no store; a publishing run does", async (t) => {
  const root = appFixture(t);
  const tokenAsked = [];
  const deps = { ...quiet, fetchImpl: standIn({}), resolveToken: () => { tokenAsked.push(true); return "stand-in-token"; } };
  const build = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "mac", publishing: false, deps: { ...deps, signingSession: () => ({ guiRunner: false, reason: "Aqua" }) } });
  assert.equal(tokenAsked.length, 0);
  assert.equal(build.some((check) => check.name === "upload-key"), false);
  await lateStopChecks({ appRoot: root, repoRoot: root, platform: "mac", publishing: true, deps: { ...deps, signingSession: () => ({ guiRunner: false, reason: "Aqua" }) } });
  assert.equal(tokenAsked.length, 1);
});

test("a signing agent loaded in launchd but silent is busy, a warning; one not loaded fails", async (t) => {
  const root = appFixture(t);
  const session = { signingSession: () => ({ guiRunner: true, reason: "stand-in SSH session" }) };
  const busy = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "mac", deps: { ...quiet, ...session, fetchImpl: standIn({}), signingAgent: () => ({ running: false, loaded: true, code: "MAC_SIGNING_AGENT_TIMEOUT" }) } });
  assert.equal(busy.find((check) => check.name === "signing-agent").status, "warn");
  const down = await lateStopChecks({ appRoot: root, repoRoot: root, platform: "mac", deps: { ...quiet, ...session, fetchImpl: standIn({}), signingAgent: () => ({ running: false, loaded: false, code: "MAC_SIGNING_AGENT_UNAVAILABLE" }) } });
  const fix = down.find((check) => check.name === "signing-agent").fix;
  assert.equal(down.find((check) => check.name === "signing-agent").status, "fail");
  assert.match(fix, /right-release signing-agent install/);
});
