// AA04 (Pulse Tier 1 t8): the compile stage's output census walked the shared Cargo target (153,613 files) and hashed the built
// programs (244 MB) for 3.9 s while the broker sat idle, on a broker host whose run went on to package, where the census decides nothing.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { compileOutputsRecord, compileReuseProblem, compileStageReuse } from "./gate-stages.mjs";

test("AA04: with a skip reason the record walks nothing and hashes nothing", () => {
  let walked = 0; let hashed = 0;
  const rec = compileOutputsRecord({ dirs: ["D:/t", "D:/t"], env: {}, builtBins: { "D:/t": { profile: "x86_64-pc-windows-msvc/release", bins: ["pulse"] } }, census: () => { walked += 1; return { dirs: ["D:/t"], entries: 1, digest: "d", truncated: false, missing: [] }; }, binaries: () => { hashed += 1; return []; }, skip: "a broker host whose run goes on to the package stage" });
  assert.equal(walked, 0, "no census walk");
  assert.equal(hashed, 0, "no program hashed");
  assert.deepEqual(rec.dirs, ["D:/t"]);
  assert.match(compileReuseProblem({ outputs: rec }, { env: {} }) ?? "", /were not censused \(a broker host/);
  assert.equal(compileStageReuse({ outputsProblem: compileReuseProblem({ outputs: rec }, { env: {} }), executorKind: "broker", stages: ["check", "compile"], sealedIntact: false }), "rerun", "a later compile-only run never skips on it");
});

test("AA04: without a skip reason the census is taken as before", () => {
  let walked = 0;
  const rec = compileOutputsRecord({ dirs: ["D:/t"], env: {}, census: () => { walked += 1; return { dirs: ["D:/t"], entries: 2, digest: "abc", truncated: false, missing: [] }; } });
  assert.equal(walked, 1);
  assert.equal(rec.digest, "abc");
});

test("AA04: the compile stage skips the census on a broker host only when the package stage follows", () => {
  const gate = fs.readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");
  assert.match(gate, /const censusSkip = executor\.kind === "broker" && stages\.includes\("package"\) \?/);
  assert.match(gate, /compileOutputsRecord\(\{ dirs: compiledDirs, env: o\.env, builtBins: compiledBins, skip: censusSkip \}\)/);
});
