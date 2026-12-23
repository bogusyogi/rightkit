// GB-29: direct Linux origin trust (GATE-CONTRACT GC-L01). The verifier re-derives what it can from the commit and grants nothing for what it cannot; every adversarial record is refused by name.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import test from "node:test";
import { BROKER_ONLY_FIELDS, DIRECT_ORIGIN_REFUSED, DIRECT_ORIGIN_SCHEMA, buildDirectOrigin, candidateIdentity, directStageEvidence, reconcileClaim, verifyDirectOrigin } from "./direct-origin.mjs";

const commit = "a".repeat(40), tree = "b".repeat(40), artifactSha256 = "c".repeat(64), contentSha256 = "d".repeat(64), policyDigest = "e".repeat(64);
const unit = { kind: "npm", name: "@rightkit/demo", version: "1.2.3" };
const repository = "bogusyogi/rightkit";
const expected = { repository, commit, tree, unit, registry: "npm", contentSha256 };
const stages = () => ({ compile: directStageEvidence({ stage: "compile", commit, tree, command: "cargo build --locked" }), package: directStageEvidence({ stage: "package", commit, tree, command: "pnpm pack", outputSha256: artifactSha256 }) });
const record = (over = {}) => ({ ...buildDirectOrigin({ repository, commit, tree, unit, registry: "npm", platform: "linux", artifact: { artifactSha256, contentSha256 }, stages: stages() }), ...over });
const refused = (r, pattern, over = expected) => assert.throws(() => verifyDirectOrigin(r, over), (e) => e.code === DIRECT_ORIGIN_REFUSED && pattern.test(e.message), String(pattern));

test("[GB-29] a direct Linux origin record whose every bound field equals the verifier's own value is admitted, and carries no broker field", () => {
  const r = record();
  assert.equal(r.schema, DIRECT_ORIGIN_SCHEMA);
  assert.deepEqual(r.executor, { kind: "direct", platform: "linux" });
  assert.equal(verifyDirectOrigin(r, expected).candidate, r.candidate);
  assert.equal(r.candidate, candidateIdentity({ repository, commit, tree, unit, registry: "npm", artifact: { artifactSha256, contentSha256 } }));
  assert.equal(JSON.stringify(r).includes("provenance"), false);
  // A crate is bound by its archive digest, which the verifier recomputes too.
  const crate = { kind: "cargo", name: "rightkit-demo", version: "0.1.0" };
  const c = buildDirectOrigin({ repository, commit, tree, unit: crate, registry: "crates", platform: "linux", artifact: { artifactSha256 }, stages: stages() });
  assert.ok(verifyDirectOrigin(c, { repository, commit, tree, unit: crate, registry: "crates", artifactSha256 }));
  refused(c, /not the .* the verifier recomputed/, { repository, commit, tree, unit: crate, registry: "crates", artifactSha256: "9".repeat(64) });
});

test("[GB-29] negative: a fabricated broker receipt, a broker executor, a Mac or Windows direct record and an unknown shape are refused", () => {
  for (const field of BROKER_ONLY_FIELDS) refused(record({ [field]: "x" }), new RegExp(`directOrigin\\.${field} is a broker receipt field`), expected);
  const nested = record(); nested.stages = nested.stages.map((s, i) => (i === 0 ? { ...s, provenance: { payload: {} } } : s));
  refused(nested, /stages\[0\]\.provenance is a broker receipt field/);
  refused(record({ executor: { kind: "broker", platform: "linux" } }), /not a direct Linux origin/);
  for (const platform of ["darwin", "win32"]) refused(record({ executor: { kind: "direct", platform } }), /Mac and Dell builds are broker-attested, never direct/);
  refused(record({ extra: 1 }), /unexpected or missing keys/);
  refused(record({ schema: "rightkit.direct-origin/2" }), /schema/);
  refused("not a record", /not an object/);
});

test("[GB-29] negative: a record for another repository, commit, tree, unit, version, registry or content is refused; so is a stale tree or a replayed candidate", () => {
  refused(record(), /repository/, { ...expected, repository: "someone/else" });
  refused(record(), /commit/, { ...expected, commit: "f".repeat(40) });
  refused(record(), /real tree/, { ...expected, tree: "f".repeat(40) });
  refused(record(), /covers/, { ...expected, unit: { ...unit, version: "9.9.9" } });
  refused(record(), /covers/, { ...expected, unit: { ...unit, name: "@rightkit/other" } });
  refused(record(), /registry/, { ...expected, registry: "crates" });
  refused(record(), /content sha256 .* recomputed/, { ...expected, contentSha256: "0".repeat(64) });
  refused(record(), /no recomputed content digest/, { ...expected, contentSha256: undefined });
  // The snapshot changed during a stage: the record is no evidence.
  const stale = record(); stale.stages[0] = { ...stale.stages[0], treeAtExit: "9".repeat(40) };
  refused(stale, /snapshot tree changed/);
  const otherTree = record(); otherTree.stages[1] = { ...otherTree.stages[1], tree: "9".repeat(40) };
  refused(otherTree, /another commit or tree/);
  const failed = record(); failed.stages[1] = { ...failed.stages[1], ok: false };
  refused(failed, /not a passed package/);
  const wrongOutput = record(); wrongOutput.stages[1] = { ...wrongOutput.stages[1], outputSha256: "1".repeat(64) };
  refused(wrongOutput, /not the record's artifact/);
  refused(record({ stages: [record().stages[0]] }), /stage records/);
  refused(record({ stages: [record().stages[1], record().stages[0]] }), /not a passed compile/);
  // An edited record no longer matches the identity its own fields give.
  refused(record({ artifact: { artifactSha256: "2".repeat(64), contentSha256 } }), /output is not the record's artifact|candidate identity/);
  refused(record({ candidate: "3".repeat(64) }), /candidate identity/);
});

test("[GB-29] the same candidate JOINS an existing claim; a different candidate or different bytes for one dispatch key is REJECTED, never replaced", () => {
  const r = record();
  const first = reconcileClaim(null, r);
  assert.equal(first.action, "claim");
  const existing = { key: first.key, candidate: r.candidate, artifactSha256 };
  assert.equal(reconcileClaim(existing, r).action, "join");
  const other = buildDirectOrigin({ repository, commit, tree, unit, registry: "npm", platform: "linux", artifact: { artifactSha256: "4".repeat(64), contentSha256 }, stages: { ...stages(), package: directStageEvidence({ stage: "package", commit, tree, command: "pnpm pack", outputSha256: "4".repeat(64) }) } });
  assert.throws(() => reconcileClaim(existing, other), (e) => e.code === DIRECT_ORIGIN_REFUSED && /conflicting bytes are rejected/.test(e.message));
  assert.throws(() => reconcileClaim({ ...existing, key: "0".repeat(64) }, r), /another dispatch key/);
});

const dell = { host: "dell", runtime: { kind: "wsl2", os: "linux", arch: "x86_64", libc: "glibc", available: true } };
const mac = { host: "mac", runtime: { kind: "vm", os: "linux", arch: "aarch64", libc: "glibc", available: true } };
const declared = (...targets) => ({ targets: { linux: targets } });
