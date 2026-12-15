import assert from "node:assert/strict";
import { engineCases, requirePasses } from "./gate-regressions.mjs";
import { OWNER_STEP } from "./hosted/gate-owner-step.mjs";

const sha = /^[0-9a-f]{40}$/;
const digest = /^[0-9a-f]{64}$/;
export const hosts = ["win32", "darwin"];

// The verifier gets its expected identity from the checked-out commit and
// the archive it downloaded, independently of either native job.
export function candidateIdentity({ record, commit, tree, version, engine, archiveSha256, run, attempt }) {
  for (const rev of [commit, tree, engine]) assert.match(rev, sha);
  for (const id of [run, attempt]) assert.match(id, /^[1-9]\d*$/);
  assert.match(archiveSha256, digest);
  assert.match(version, /\S/);
  const archive = { commit, tree, version, archiveSha256, unit: "@rightkit/release", workspace: "release-package", rel: "rightkit-release.tgz" };
  for (const [name, expected] of Object.entries({ ...archive, schema: "rightkit.gate-release-admission/1", ok: true })) {
    assert.equal(record[name], expected, "wrong producer " + name);
  }
  return { ...archive, engine, run, attempt };
}

function verifyCargo({ producer, archive, cold, changed }) {
  assert.match(producer, sha);
  assert.match(archive, digest);
  assert.deepEqual(cold.features, []);
  assert.deepEqual(changed.features, ["alternate"]);
  assert.equal(cold.owner, changed.owner);
  for (const phase of [cold, changed]) {
    assert.ok(/^.+\/rk_archive_probe\/b:\d+$/.test(phase.owner) && phase.owner.endsWith("/" + OWNER_STEP), "owner " + phase.owner);
    assert.match(phase.key, digest);
    assert.match(phase.library, digest);
    assert.match(phase.job, /\S/);
    assert.match(phase.commit, sha);
    assert.notEqual(phase.commit, producer);
  }
  for (const key of ["commit", "key", "job", "library"]) assert.notEqual(cold[key], changed[key], "unchanged " + key);
}

export function qualification(identity, reports) {
  assert.equal(reports.length, hosts.length, "need both native results");
  for (const [index, host] of hosts.entries()) {
    const report = reports[index];
    assert.equal(report.schema, "rightkit.gate-native/1");
    assert.equal(report.platform, host);
    assert.equal(report.ok, true);
    assert.deepEqual(report.identity, identity, "wrong candidate or run for " + host);
    verifyCargo(report.cargo);
    requirePasses(engineCases(host), report.regressions);
    assert.match(report.journey.substituted, digest);
    assert.notEqual(report.journey.substituted, report.journey.executable, "no substitution");
    for (const hash of [report.gate, report.checker, report.journey.executable]) assert.match(hash, digest);
    const revisions = ["initial", "stale", "valid", "failed"].map((key) => report.journey[key]);
    for (const rev of revisions) assert.match(rev, sha);
    assert.equal(new Set(revisions).size, revisions.length, "missing native transition");
  }
  return { schema: "rightkit.gate-qualification/1", ok: true, identity, reports };
}
