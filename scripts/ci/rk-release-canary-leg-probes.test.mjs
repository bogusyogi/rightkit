import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { ROUTE_STAGES, detectRoute, runRouteProbe } from "./rk-release-canary-leg.mjs";
import { tmp, sha256, tgz, cli, PASS_BODY, LEG_HOST, runLeg, manifestFor, cellOf } from "./rk-release-canary-leg-fixtures.mjs";

test("runLeg: both sides run in place on the live checkout; candidate-only --gates; --admission never; classification and tree writes", async (t) => {
  const { manifest, bundle, platform } = manifestFor(t, { clean: "pass", failing: "fail", fatal: "fatal", boom: "crash", writer: "write" });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  assert.equal(receipt.cells.length, 10);
  for (const side of ["baseline", "candidate"]) {
    assert.equal(cellOf(receipt, "clean", side).status, "pass");
    assert.equal(cellOf(receipt, "failing", side).status, "fail");
    assert.deepEqual(cellOf(receipt, "failing", side).failNames, ["ownership"]);
    assert.equal(cellOf(receipt, "fatal", side).status, "fatal");
    assert.equal(cellOf(receipt, "fatal", side).fatal.signature, "app boom at <path>");
    assert.equal(cellOf(receipt, "boom", side).status, "crash");
    assert.equal(cellOf(receipt, "clean", side).compilerCache, true);
    assert.equal(cellOf(receipt, "clean", side).treeChanged, false);
    assert.equal(cellOf(receipt, "clean", side).seconds >= 0, true);
  }
  assert.equal(cellOf(receipt, "clean", "candidate").gatesRun, true);
  assert.equal(cellOf(receipt, "clean", "baseline").gatesRun, false);
  assert.match(cellOf(receipt, "clean", "candidate").normalized, /args: doctor --config right-release\.config\.mjs --platform \w+ --gates/);
  assert.doesNotMatch(cellOf(receipt, "clean", "baseline").normalized, /--gates/);
  for (const c of receipt.cells) assert.doesNotMatch(c.normalized, /--admission/);
  for (const c of receipt.cells) {
    assert.equal(c.head, manifest.repos[c.repoDir].sha, "the live HEAD is recorded");
    assert.equal(c.headMatchesPin, true);
  }
  // The baseline cell runs first in the live tree and its write stays there (never cleaned): the baseline cell carries
  // the finding, and the candidate cell, which rewrites the same bytes, sees no change.
  const writer = cellOf(receipt, "writer", "baseline");
  assert.equal(writer.status, "pass");
  assert.equal(writer.treeChanged, true);
  assert.deepEqual(writer.treeDelta.filter((l) => !l.startsWith("+content ")), ["+?? sub/stray.txt"]);
  assert.ok(writer.treeDelta.some((l) => /^\+content sub\/stray\.txt file /.test(l)), "the new file's bytes are in the delta");
  assert.equal(writer.dirty, 0, "read before the doctor ran");
  assert.equal(cellOf(receipt, "writer", "candidate").dirty, 1, "the earlier cell's write is now the checkout's dirt");
  assert.equal(cellOf(receipt, "writer", "candidate").treeChanged, false);
  assert.equal(receipt.sides.candidate.supportsGates, true);
  assert.equal(receipt.sides.baseline.supportsGates, false);
  void platform;
});

test("runLeg: a side whose tarball digest is wrong makes every cell on it infrastructure, not a verdict", async (t) => {
  const { manifest, bundle } = manifestFor(t, { clean: "pass" });
  manifest.artifacts.candidate.sha256 = "0".repeat(64);
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  assert.equal(cellOf(receipt, "clean", "candidate").status, "infra");
  assert.equal(cellOf(receipt, "clean", "baseline").status, "pass");
  assert.match(receipt.sideErrors.candidate, /differs from the manifest/);
});

test("runLeg: a candidate >= 0.6.4 that cannot run --gates makes every candidate cell incomplete (infra), not green", async (t) => {
  const { manifest, bundle } = manifestFor(t, { clean: "pass" });
  const bodyless = path.join(bundle, "candidate.tgz");
  fs.writeFileSync(bodyless, tgz({ "package.json": JSON.stringify({ name: "@rightkit/release", version: "0.6.4" }), "cli/right-release.mjs": cli(PASS_BODY), "release.mjs": "// the flag moved somewhere unrecognisable" }));
  manifest.artifacts.candidate = { file: "candidate.tgz", sha256: sha256(fs.readFileSync(bodyless)), version: "0.6.4" };
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  const c = cellOf(receipt, "clean", "candidate");
  assert.equal(c.status, "infra");
  assert.match(c.detail, /cannot run doctor --gates/);
  assert.equal(c.attempts, 2);
  assert.equal(cellOf(receipt, "clean", "baseline").status, "pass");
  assert.equal(receipt.sides.candidate.supportsGates, false);
});

test("runLeg: a probe the broker refuses makes every cell of the leg infrastructure, and no cell runs", async (t) => {
  const { manifest, bundle } = manifestFor(t, { clean: "pass", other: "pass" }, {
    candidateFiles: { "managed-cargo.mjs": 'export function runCargoSync() { return { status: 1, stdout: "", stderr: "RK_NOT_PRIMARY_CHECKOUT: <path> is not a primary checkout" }; }\n' },
    files: { "sub/Cargo.toml": '[package]\nname = "x"\nversion = "0.1.0"\n' },
  });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  assert.equal(receipt.admissionProbe.ran, true);
  assert.equal(receipt.admissionRefused, "RK_NOT_PRIMARY_CHECKOUT");
  assert.equal(receipt.cells.length, 4);
  for (const c of receipt.cells) {
    assert.equal(c.status, "infra");
    assert.equal(c.detail, "broker admission: RK_NOT_PRIMARY_CHECKOUT");
    assert.equal(c.attempts, undefined, "no cell ran, so none was retried");
  }
});

test("runLeg: a probe that cannot run (no managed-cargo in the candidate) records why and refuses nothing", async (t) => {
  const { manifest, bundle } = manifestFor(t, { clean: "pass" }, { files: { "sub/Cargo.toml": '[package]\nname = "x"\nversion = "0.1.0"\n' } });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  assert.equal(receipt.admissionProbe.ran, false);
  assert.match(receipt.admissionProbe.detail, /managed-cargo/);
  assert.equal(receipt.admissionRefused, null);
  assert.equal(cellOf(receipt, "clean", "candidate").status, "pass");
});

test("detectRoute and runRouteProbe: a gate that does not list --route is never run with it", async (t) => {
  const dir = tmp(t);
  const old = path.join(dir, "old"); fs.mkdirSync(path.join(old, "bin"), { recursive: true });
  const log = path.join(dir, "log.txt");
  fs.writeFileSync(path.join(old, "bin", "rightkit-gate.mjs"), `import fs from "node:fs"; fs.appendFileSync(${JSON.stringify(log)}, process.argv.slice(2).join(" ") + "\\n"); if (process.argv.includes("--help")) console.log("usage: rightkit-gate --to check|compile"); else console.log("BUILD RAN");`);
  assert.equal(detectRoute({ releaseDir: old }).supportsRoute, false);
  assert.equal(detectRoute({ releaseDir: path.join(dir, "none") }).supportsRoute, false);
  await assert.rejects(runRouteProbe({ gateBin: path.join(old, "bin", "rightkit-gate.mjs"), appRoot: dir, platform: "mac", stage: "dev" }), /does not support --route/);
  assert.doesNotMatch(fs.readFileSync(log, "utf8"), /--to dev/, "the old gate was only asked --help");
});

test("runLeg: every cell probes compile and package on a candidate that answers --route; the baseline without it records no routes", async (t) => {
  const log = path.join(tmp(t), "gate.log");
  process.env.FAKE_GATE_LOG = log; t.after(() => { delete process.env.FAKE_GATE_LOG; });
  const { manifest, bundle } = manifestFor(t, { clean: "pass" });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  const c = cellOf(receipt, "clean", "candidate"), b = cellOf(receipt, "clean", "baseline");
  assert.equal(c.routeSupported, true);
  assert.deepEqual(c.routes.map((r) => r.stage), ROUTE_STAGES);
  assert.ok(c.routes.every((r) => r.status === "ok" && r.route.refusal === null && r.route.route === "checkout"));
  assert.equal(b.routeSupported, false);
  assert.deepEqual(b.routes, []);
  assert.equal(receipt.sides.candidate.supportsRoute, true);
  assert.equal(receipt.sides.baseline.supportsRoute, false);
  const argv = fs.readFileSync(log, "utf8").trim().split("\n").filter((l) => !l.includes("--help"));
  assert.equal(argv.length, 2);
  assert.ok(argv.every((l) => l.includes("--route") && /--platform \w+$/.test(l)), argv.join("|"));
  assert.equal(c.treeChanged, false);
});

test("runLeg: a probe that refuses, crashes or prints junk is recorded per stage", async (t) => {
  const refusal = { code: "RK_SNAPSHOT_CARRIER_NOT_WIRED", stage: "compile", message: "m" };
  const { manifest, bundle } = manifestFor(t, { refuses: "pass", crashes: "pass" }, { files: {} });
  // per-app files: add route.json to the first repo and a crash mode to the second, inside the committed checkouts' sub/ directory
  const ws = manifest.hosts[LEG_HOST].workspaceRoot;
  fs.writeFileSync(path.join(ws, "repo-refuses", "sub", "route.json"), JSON.stringify({ compile: { refusal, route: "snapshot" } }));
  fs.writeFileSync(path.join(ws, "repo-crashes", "sub", "route-mode.txt"), "crash\n");
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  const r = cellOf(receipt, "refuses", "candidate");
  assert.equal(r.routes.find((x) => x.stage === "compile").route.refusal.code, "RK_SNAPSHOT_CARRIER_NOT_WIRED");
  assert.equal(r.routes.find((x) => x.stage === "package").route.refusal, null);
  const k = cellOf(receipt, "crashes", "candidate");
  assert.ok(k.routes.every((x) => x.status === "crash" && /exit 139/.test(x.detail)));
});

test("runLeg: a candidate >= 0.6.14 whose gate cannot answer --route makes every candidate cell incomplete (infra), not green", async (t) => {
  const { manifest, bundle } = manifestFor(t, { clean: "pass" }, { candidateFiles: { "bin/rightkit-gate.mjs": 'console.log("usage: rightkit-gate --to check|compile");' } });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  const c = cellOf(receipt, "clean", "candidate");
  assert.equal(c.status, "infra");
  assert.match(c.detail, /cannot run rightkit-gate --route/);
  assert.equal(cellOf(receipt, "clean", "baseline").status, "pass");
});
