import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { SidecarIdentityError, checkSidecarIdentity, findPreviousSealed, runSidecarIdentityGuard } from "./macos-sidecar-identity.mjs";

const sidecarPath = path.join("Contents", "MacOS", "engine");

function writeApp(app, engine) {
  mkdirSync(path.join(app, "Contents", "MacOS"), { recursive: true });
  writeFileSync(path.join(app, "Contents", "Info.plist"), "plist");
  writeFileSync(path.join(app, sidecarPath), engine);
}

function fixture(t, { candidate = "engine-v1", prior } = {}) {
  const appRoot = mkdtempSync(path.join(os.tmpdir(), "rk-sidecar-test-"));
  t.after(() => rmSync(appRoot, { recursive: true, force: true }));
  writeApp(path.join(appRoot, "Demo.app"), candidate);
  if (prior !== undefined) {
    const sealed = path.join(appRoot, ".right-release", "sealed", "demo-1", "mac");
    mkdirSync(sealed, { recursive: true });
    writeFileSync(path.join(sealed, "release-manifest.json"), JSON.stringify({ files: [{ name: "Demo.app.tar.gz" }] }));
  }
  const run = (command, args) => {
    if (command === "/usr/libexec/PlistBuddy") return { status: 0, stdout: "app.demo\n" };
    if (command === "tar") {
      writeApp(path.join(args[3], "Demo.app"), prior);
      return { status: 0, stdout: "" };
    }
    if (args[0] === "-dv") return { status: 0, stdout: "", stderr: "Identifier=app.demo.engine\n" };
    return { status: 0, stdout: "" };
  };
  return { appRoot, appPath: "Demo.app", appName: "Demo", appId: "app.demo", sidecarPath, sidecarId: "app.demo.engine", receiptKind: "identity", env: {}, platform: "darwin", run };
}

test("first release is a baseline and writes a receipt", (t) => {
  const input = fixture(t);
  const outcome = checkSidecarIdentity(input);
  assert.equal(outcome.result, "baseline");
  const receipt = JSON.parse(readFileSync(path.join(input.appRoot, ".right-release", "receipts", "identity.json"), "utf8"));
  assert.equal(receipt.currentUnsignedSha256, outcome.current);
});

test("same unsigned sidecar passes, a changed one fails until acknowledged", (t) => {
  assert.equal(checkSidecarIdentity(fixture(t, { prior: "engine-v1" })).result, "unchanged");
  const changed = fixture(t, { candidate: "engine-v2", prior: "engine-v1" });
  let current;
  assert.throws(() => checkSidecarIdentity(changed), (error) => {
    current = error.message.match(/current=(\w+)/)?.[1];
    return error instanceof SidecarIdentityError && /digest change/.test(error.message);
  });
  assert.equal(checkSidecarIdentity({ ...changed, acknowledgedDigest: current }).result, "changed_acknowledged");
});

test("wrong identifiers and hosts fail closed", (t) => {
  const input = fixture(t);
  assert.throws(() => checkSidecarIdentity({ ...input, appId: "app.other" }), /candidate app identifier must be app\.other/);
  assert.throws(() => checkSidecarIdentity({ ...input, sidecarId: "app.other" }), /identifier must be app\.other/);
  assert.throws(() => checkSidecarIdentity({ ...input, platform: "linux" }), /must run on macOS/);
});

test("the preSeal command checks the named app, prints one line, and a refused change sets exit code 1", (t) => {
  const before = process.exitCode;
  t.after(() => { process.exitCode = before; });
  const run = (options) => {
    const identity = fixture(t, options);
    const lines = { log: [], error: [] };
    process.exitCode = 0;
    runSidecarIdentityGuard(
      { label: "guard", manifestPath: "Cargo.toml", target: "aarch64-apple-darwin", ...identity },
      { argv: ["node", "guard.mjs", "--app", "Demo.app"], log: (line) => lines.log.push(line), error: (line) => lines.error.push(line) },
    );
    const exitCode = process.exitCode;
    process.exitCode = before;
    return { ...lines, exitCode };
  };
  const first = run({});
  assert.equal(first.exitCode, 0);
  assert.match(first.log.join(), /^guard: baseline unsigned=[0-9a-f]{64}$/);
  assert.match(run({ prior: "engine-v1" }).log.join(), /^guard: unchanged unsigned=/);
  const changed = run({ candidate: "engine-v2", prior: "engine-v1" });
  assert.equal(changed.exitCode, 1);
  assert.deepEqual(changed.log, []);
  assert.match(changed.error.join(), /^guard: unexpected unsigned .*digest change before seal/);
});

test("the preSeal command does not swallow an error that is not a refusal", () => {
  const broken = () => { throw new TypeError("broken"); };
  assert.throws(() => runSidecarIdentityGuard({ label: "guard", appRoot: ".", appName: "Demo" }, { argv: ["--app", "Demo.app"], check: broken }), /broken/);
});

test("previous sealed release is the newest other release with a manifest", (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-sealed-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const [release, seconds] of [["old", 1000], ["newer", 2000], ["current", 3000]]) {
    const dir = path.join(root, release, "mac");
    mkdirSync(dir, { recursive: true });
    writeFileSync(path.join(dir, "release-manifest.json"), "{}");
    utimesSync(dir, seconds, seconds);
  }
  assert.equal(findPreviousSealed(root, "current"), path.join(root, "newer", "mac"));
  assert.equal(findPreviousSealed(path.join(root, "absent"), "current"), null);
});
