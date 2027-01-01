import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { parseYaml } from "./workflow-yaml.mjs";

const { jobs } = parseYaml(readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8"));
for (const host of ["windows", "macos"]) {
  const { steps } = jobs[`shards-${host}`];
  const stores = steps.filter((s) => /gate and its build store/.test(s.name));
  test(`${host} repeated dispatches and empty-key shards save independently`, () => {
    assert.equal(stores.length, 2);
    const [restore, save] = stores;
    assert.equal(restore.with.key, save.with.key);
    for (const field of ["matrix.id", "github.run_id", "github.sha", "github.run_attempt"]) {
      assert.ok(save.with.key.includes("${{ " + field + " }}"), field);
    }
    assert.doesNotMatch(restore.with["restore-keys"], /run_id|run_attempt|github.sha/);
  });
  test(`${host} Rust downloads survive compiler-store misses without carrying passes`, () => {
    const registry = steps.find((s) => s.name === "Restore locked Cargo downloads");
    assert.ok(registry);
    assert.equal(registry.if, "${{ matrix.rust }}");
    assert.match(registry.uses, /^actions\/cache\/restore@[a-f0-9]{40}$/);
    assert.deepEqual(registry.with.path.trim().split("\n"), ["~/.cargo/registry/index/", "~/.cargo/registry/cache/"]);
    assert.match(registry.with.key, /hashFiles\('Cargo.lock'\)/);
    const save = steps.find((s) => s.name === "Save locked Cargo downloads");
    assert.match(save.uses, /^actions\/cache\/save@[a-f0-9]{40}$/);
    assert.equal(save.with.path, registry.with.path);
    assert.equal(save.with.key, registry.with.key);
    assert.match(save.with.key, /github\.run_id.*github\.run_attempt/);
    assert.doesNotMatch(registry.with["restore-keys"], /matrix\.|github\./);
    assert.ok(save.if.includes("matrix.id == needs.plan.outputs." + host + "_cargo_writer"));
    assert.match(save.if, /!startsWith\(steps\.downloads\.outputs\.cache-matched-key/);
    assert.equal(jobs.plan.outputs[host + "_cargo_writer"], "${{ steps.plan.outputs." + host + "_cargo_writer }}");
    assert.ok(stores.every((s) => !s.with.path.includes(".cargo/registry")));
    const install = steps.find((s) => /Install the published RustRight/.test(s.name));
    assert.ok(steps.indexOf(registry) < steps.indexOf(install) && steps.indexOf(install) < steps.indexOf(save));
    assert.match(install.run, /fetch \. --workspace host-tools/);
    assert.doesNotMatch(install.run, /cache-hit/);
  });
}
