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
const quiet = { resolveToken: () => "stand-in-token", porcelain: () => "", onPath: () => true };

test("exact pins: package.json pins written as one version, the release tool among them", () => {
  const pins = exactPins({ packageJson: JSON.stringify({ dependencies: { "@rightkit/release": RC38, react: "^18.0.0" }, devDependencies: { left: "1.2.3" } }) });
  assert.deepEqual(pins.map((pin) => `${pin.name}@${pin.version}`), [`@rightkit/release@${RC38}`, "left@1.2.3"]);
});

test("exact pins: Cargo pins in dependency tables only, inline and table forms, never the package's own version", () => {
  const cargo = [
    "[package]", 'version = "0.1.0"', "[dependencies]", 'rightkit-fs = "0.5.4"', 'serde = { version = "=1.0.1", features = ["derive"] }',
    'tokio = "1"', "[dependencies.rightkit-hotkeys]", 'version = "0.1.9"', "[build-dependencies]", 'cc = "1.2.3" # build', "",
  ].join("\n");
  assert.deepEqual(exactPins({ cargoToml: cargo }).map((pin) => `${pin.name}@${pin.version}`), ["rightkit-fs@0.5.4", "serde@1.0.1", "rightkit-hotkeys@0.1.9", "cc@1.2.3"]);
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
    config: { app: "demo", version: "0.1.194", qa: {} }, appRoot: root, repoRoot: root, platform: "mac",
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
    config: { app: "demo", version: "0.1.194", qa: {} }, appRoot: root, repoRoot: root, platform: "mac",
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
