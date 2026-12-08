import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { planScans, FROZEN_EVIDENCE_DIRS } from "./deterministic-scans.mjs";

test("frozen evidence: shellcheck reads every shell script except the R2.2 audit pack", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-frozen-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const pack = "docs/audits/2026-12-06-release-gate-R2.2/proof/run.sh";
  const live = "scripts/tool.sh";
  for (const f of [pack, live]) {
    fs.mkdirSync(path.join(root, path.dirname(f)), { recursive: true });
    fs.writeFileSync(path.join(root, f), "#!/usr/bin/env bash\ncd \"$1\"\n");
  }
  assert.ok(FROZEN_EVIDENCE_DIRS.includes("docs/audits/2026-12-06-release-gate-R2.2/"));
  const { scans } = planScans({ changed: [pack, live], contentRoot: root, rustUnits: [], npmUnits: [] });
  const row = scans.find((s) => s.id === "shellcheck");
  assert.ok(row, "the live script is still checked");
  assert.ok(row.args.includes(live));
  assert.ok(!row.args.includes(pack), "the frozen pack is not");
  const onlyPack = planScans({ changed: [pack], contentRoot: root, rustUnits: [], npmUnits: [] });
  assert.equal(onlyPack.scans.find((s) => s.id === "shellcheck"), undefined);
});
