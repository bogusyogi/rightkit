import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { parseYaml } from "./workflow-yaml.mjs";
import { candidateIdentity, qualification } from "./gate-native-result.mjs";
import { engineCases, goPasses } from "./gate-regressions.mjs";
import { OWNER_STEP } from "./hosted/gate-owner-step.mjs";

// Data integrity tests only. The gate and Cargo actually run in the native jobs.
const archive = { unit: "@rightkit/release", version: "1.2.3", workspace: "release-package", rel: "rightkit-release.tgz",
  commit: "a".repeat(40), tree: "b".repeat(40), archiveSha256: "c".repeat(64) };
const record = { ...archive, schema: "rightkit.gate-release-admission/1", ok: true };
const request = { ...archive, record, engine: "d".repeat(40), run: "123", attempt: "2" };
const identity = candidateIdentity(request);
const phase = (digit, features) => ({ owner: "example/rk_archive_probe/" + OWNER_STEP, job: "job-" + digit, features,
  key: digit.repeat(64), library: digit.repeat(64), commit: digit.repeat(40) });
const cargo = { producer: "c".repeat(40), archive: "d".repeat(64), cold: phase("1", []), changed: phase("2", ["alternate"]) };
const reports = ["win32", "darwin"].map((platform) => ({ schema: "rightkit.gate-native/1", platform, ok: true, identity,
  cargo, regressions: engineCases(platform), gate: "5".repeat(64), checker: "6".repeat(64), journey: { substituted: "8".repeat(64), initial: "1".repeat(40), stale: "2".repeat(40),
    valid: "3".repeat(40), failed: "4".repeat(40), executable: "7".repeat(64) } }));

test("archive admission requires the checked-out revision, package and downloaded digest", () => {
  for (const key of Object.keys(record)) {
    assert.throws(() => candidateIdentity({ ...request, record: { ...record, [key]: null } }), /wrong producer/);
  }
});

test("qualification binds both native legs to the same attempt, revision, engine and archive", () => {
  assert.equal(qualification(identity, reports).ok, true);
  for (const pair of [reports.slice(1), [reports[0], reports[0]], [...reports, reports[0]]]) {
    assert.throws(() => qualification(identity, pair));
  }
  for (const change of [
    { ok: false }, { gate: "" }, { checker: "" }, { schema: null }, { platform: "linux" },
    { regressions: undefined }, { regressions: [] },
    { cargo: undefined }, { cargo: { ...cargo, archive: null } },
    ...Object.keys(cargo.changed).map(key => ({ cargo: { ...cargo, changed: {
      ...cargo.changed, [key]: key === "owner" ? "foreign/rk_archive_probe/b:1" : cargo.cold[key],
    } } })),
    { journey: { ...reports[0].journey, substituted: reports[0].journey.executable } },
    ...Object.keys(identity).map((key) => ({ identity: { ...identity, [key]: "different" } })),
    ...Object.keys(reports[0].journey).map((key) => ({ journey: { ...reports[0].journey, [key]: null } })),
    { journey: { ...reports[0].journey, failed: reports[0].journey.valid } },
  ]) {
    for (const i of [0, 1]) {
      const mutated = [...reports];
      mutated[i] = { ...mutated[i], ...change };
      assert.throws(() => qualification(identity, mutated));
    }
  }
});

test("the join takes the owner step the Cargo journey compiles in, and no other", async () => {
  const { consumerPlan } = await import("./hosted/gate-cargo-e2e.mjs");
  const index = Number(OWNER_STEP.slice(2)) - 1;
  for (const alternate of [false, true]) assert.match(consumerPlan(alternate).workspaces[0].b[index], /--no-run/);
  for (const step of ["b:1", "b:3", "build:1"]) {
    const moved = { ...cargo, cold: { ...cargo.cold, owner: "example/rk_archive_probe/" + step },
      changed: { ...cargo.changed, owner: "example/rk_archive_probe/" + step } };
    assert.throws(() => qualification(identity, reports.map(r => ({ ...r, cargo: moved }))), /owner/);
  }
});

test("a missing slot test cannot be replaced by another pass, even at equal count", () => {
  for (const [i, report] of reports.entries()) {
    const regressions = [...report.regressions];
    const slot = regressions.indexOf("gate/e2e:TestOutsideAnotherRepositoryBuildsWhileTheTestsRun");
    assert.ok(slot >= 0);
    regressions[slot] = regressions[slot + 1];
    const pair = reports.with(i, { ...report, regressions });
    assert.throws(() => qualification(identity, pair), /substituted regression/);
  }
});

test("a green Go package cannot hide an empty selection, skip, failure or partial run", () => {
  const event = (Action, Test) => JSON.stringify({ Package: "gate", Action, Test });
  const expected = ["gate:TestLane"];
  const pass = event("pass", "TestLane");
  assert.deepEqual(goPasses([pass, event("pass")], expected), expected);
  for (const events of [[], [event("pass")], [event("run", "TestLane")], [pass, pass],
    [event("skip", "TestLane"), pass], [pass, event("skip", "TestLane/owner")],
    [pass, event("fail")], [event("pass", "TestOther")]]) {
    assert.throws(() => goPasses(events, expected));
  }
});

test("one manual candidate path requires both reports before emitting qualified bytes", () => {
  const workflow = parseYaml(fs.readFileSync(new URL("../../.github/workflows/r22-qualification-proof.yml", import.meta.url), "utf8"));
  assert.deepEqual(Object.keys(workflow.on), ["workflow_dispatch"]);
  assert.equal(workflow.on.workflow_dispatch.inputs.admission_commit.required, "true");
  assert.deepEqual(workflow.permissions, { contents: "read" });
  const { jobs } = workflow;
  assert.deepEqual(Object.keys(jobs).sort(), ["candidate-admission", "packaged-launcher", "qualified"]);
  for (const name of ["candidate-admission", "packaged-launcher"]) {
    const { steps } = jobs[name];
    const source = steps.find((s) => s.with?.path === "rightkit");
    assert.equal(Number(source.with["fetch-depth"]), 2, name + " needs HEAD and its parent");
    const install = steps.findIndex((s) => s.run === "pnpm install --filter rightkit-shared --filter @rightkit/release... --filter @rightkit/ci... --frozen-lockfile --ignore-scripts");
    assert.ok(install > 0 && install < steps.findIndex((s) => s.run?.includes("go build")), name + " needs the locked parser before preflight");
  }
  assert.ok(jobs["candidate-admission"].steps.some(step => step.run === "node --test scripts/ci/hosted/gate-harness-cleanup.test.mjs"));
  const replay = jobs["candidate-admission"].steps.filter(step =>
    step.run === "node scripts/ci/hosted/gate-rightkit-regressions.mjs --candidate");
  assert.equal(replay.length, 1);
  assert.equal(replay[0].if, undefined);
  assert.equal(replay[0]["continue-on-error"], undefined);
  const verdict = jobs.qualified;
  assert.deepEqual(verdict.needs, ["candidate-admission", "packaged-launcher"]);
  assert.equal(verdict.if, "always()");
  assert.equal(verdict.env.RUSTRIGHT, jobs["candidate-admission"].env.RUSTRIGHT);
  assert.equal(verdict.env.EXPECTED_DIGEST, jobs["packaged-launcher"].env.EXPECTED_DIGEST);
  const [guard] = verdict.steps;
  assert.equal(guard.env.PRODUCER, "${{ needs.candidate-admission.result }}");
  assert.equal(guard.env.NATIVE, "${{ needs.packaged-launcher.result }}");
  for (const result of ["PRODUCER", "NATIVE"]) assert.ok(guard.run.includes('test "$' + result + '" = success'));
  const downloads = verdict.steps.filter((s) => s.uses?.startsWith("actions/download-artifact@"));
  assert.deepEqual(downloads.map((s) => s.with.name), [
    "gate-package-${{ github.sha }}-${{ github.run_attempt }}", "native-Windows-${{ github.run_attempt }}", "native-macOS-${{ github.run_attempt }}",
  ]);
  assert.match(verdict.steps.at(-2).run, /qualify-gate-package\.mjs join/);
  assert.match(verdict.steps.at(-1).with.name, /^qualified-gate-/);
});
