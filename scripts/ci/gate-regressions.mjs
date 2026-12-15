// Select from the existing SSOT once. A citation, a green package or a test
// count is never a result. Keep package/file identity as well as the test name.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const root = fileURLToPath(new URL("../../", import.meta.url));
const ledger = readFileSync(resolve(root, "docs/gate-acceptance/README.md"), "utf8");
const rows = ledger.split(/\r?\n/).filter(line => line.startsWith("| L"));

// The human ledger can change, but dropping a row, changing a disposition
// or replacing an experiment requires an explicit change to this baseline.
export const baseline = createHash("sha256").update(rows.join("\n")).digest("hex");

// Keep process-level journeys separate from the ledger's source and unit checks.
export function linuxJourneys() {
  return [
    "scripts/ci/hosted/gate-release-journey.test.mjs:generate a real test command, break only the test and prove repair",
    "scripts/ci/hosted/gate-release-journey.test.mjs:desktop upload refuses the wrong tier and direct host publishing stays closed",
    "scripts/ci/hosted/gate-planner-e2e.test.mjs:L28 L25 L196 a wider edit and CPU contention do not multiply Git requests",
    "scripts/ci/hosted/gate-host-e2e.test.mjs:L55 only a helper write inside the selected snapshot breaks the release suite",
    "scripts/ci/hosted/gate-host-e2e.test.mjs:L80 host and runner distinguish readable, denied and missing required app input",
  ].sort();
}

// Every test in the SSOT end-to-end files, read from the files themselves. The annex records and the rows set
// aside have no ledger row to cite a test from, and a test no job runs is not a test.
export function ssotFileCases() {
  const dir = "scripts/ci/hosted";
  const cases = [];
  for (const name of readdirSync(resolve(root, dir)).filter(n => /^gate-ssot-[\w-]+-e2e\.test\.mjs$/.test(n)).sort()) {
    const lines = readFileSync(resolve(root, dir, name), "utf8").split(/\r?\n/);
    const titles = lines.map(line => line.match(/^test\("((?:[^"\\$]|\$(?!\{))+)",/)?.[1]).filter(Boolean);
    // A title this cannot read would be a test nothing selects. Refuse the file instead.
    assert.equal(titles.length, lines.filter(line => /^test(?:\.\w+)?\(/.test(line)).length, name + " has a test this list cannot name");
    assert.equal(new Set(titles).size, titles.length, name + " names a test twice");
    for (const title of titles) cases.push(dir + "/" + name + ":" + title);
  }
  return cases;
}

export function rightkitCases() {
  const cases = new Set(ssotFileCases());
  const journeys = new Set(linuxJourneys());
  for (const row of rows) {
    for (const [, file, name] of row.matchAll(/\[RK\]\(\.\.\/\.\.\/(\S+) "([^"]+)"\)/g)) {
      // These have separate compulsory hosted steps and need their real inputs.
      if (file === "scripts/ci/gate-native-journey.mjs" || file === "scripts/ci/hosted/gate-harness-cleanup.test.mjs") continue;
      const names = name.includes("${host}") ? ["windows", "macos"].map(h => name.replace("${host}", h)) : [name];
      // A row may cite a journey. It runs once, as a journey.
      for (const title of names) if (!journeys.has(file + ":" + title)) cases.add(file + ":" + title);
    }
  }
  return [...cases].sort();
}

// The archive also links the separate testkit module, historical mutation
// runs, and GitHub simulations. None is a native gate-module result.
export function engineCases(platform) {
  assert.ok(["win32", "darwin"].includes(platform));
  const cases = new Set([
    "gate:TestTheCompileLaneIsTheMachinesWhateverTheHome",
    "gate:TestTestsHoldTheirWorkspaceAndTheirRepositorysCopy",
    "gate/e2e:TestFive5WorkspacesCompileOneAtATimeInOneBuildFolder",
    "gate/e2e:TestStandInAClassACheckThatCompilesIsRefused",
  ]);
  for (const row of rows) {
    for (const [, file, name] of row.matchAll(/\[RR\]\(\S+\/qualification-gate\/src\/(\S+)_test\.go#L\d+ "(Test\w+)"\)/g)) {
      const windows = platform === "win32";
      if (file.endsWith(windows ? "_unix" : "_windows")) continue;
      // The first two use POSIX shell scripts. Symlinks need a Unix host.
      if (windows && ["TestPlanningDoesNotStartAGitProcessPerCheck", "TestAPinnedToolchainIsInstalledOnceAndNoStepInstallsOne",
        "TestARealPathNotMadeYetResolvesThroughTheFoldersAboveIt"].includes(name)) continue;
      if (name === "TestRev5OneDoorToCILinearDispatchAndReconciliation" ||
          name === "TestConsolidationACIWorkflowTheGateCannotStartIsRefusedBeforeAnythingRuns") continue;
      cases.add(["gate", ...file.split("/").slice(0, -1)].join("/") + ":" + name);
    }
  }
  return [...cases].sort();
}

export function requirePasses(expected, passed) {
  assert.ok(expected.length, "empty regression selection");
  assert.ok(Array.isArray(passed), "missing regression results");
  assert.deepEqual([...passed].sort(), expected, "missing, duplicated or substituted regression result");
}

export function goPasses(lines, expected) {
  const passed = [];
  for (const line of lines) {
    if (!line.trim()) continue;
    const event = JSON.parse(line);
    const id = event.Package + ":" + event.Test;
    if (["skip", "fail", "build-fail"].includes(event.Action)) assert.fail(id + " " + event.Action);
    if (event.Test && !event.Test.includes("/") && event.Action === "pass") passed.push(id);
  }
  requirePasses(expected, passed);
  return passed.sort();
}
