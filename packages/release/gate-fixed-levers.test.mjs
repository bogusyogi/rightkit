import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const sources = ["bin/rightkit-gate.mjs", "gate/install-hook.mjs", "deterministic-scans.mjs", "class-a-cache-history.mjs", "gate-serve.mjs", "snapshot.mjs"]
  .filter((f) => fs.existsSync(path.join(here, f)));

for (const name of ["RK_GATE_CACHE_DIR", "RK_GATE_LEGACY_ROWS", "RK_GATE_SERVE", "RK_GATE_JOBS", "RK_GATE_CLASS_B_JOBS", "RK_GATE_TMPDIR"]) {
  test(`the gate reads no ${name} from its caller`, () => {
    const read = new RegExp(`env\\??\\.${name}\\b|env\\[["']${name}["']\\]`);
    for (const f of sources) assert.doesNotMatch(fs.readFileSync(path.join(here, f), "utf8"), read, `${f} reads ${name}`);
  });
}

