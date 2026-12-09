import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { missingApps, recordedPresentApps } from "../generate-index.mjs";

// bogusyogi/orthic#36, proposal 6: written without the app repos, the adoption report and the port matrix shrank (412 pins to 84).
function fixture({ adoption = true, matrix = true } = {}) {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "gen-index-"));
  const root = path.join(base, "rightkit"); const workspace = path.join(base, "ws");
  fs.mkdirSync(path.join(root, "docs"), { recursive: true }); fs.mkdirSync(path.join(root, "packages/release"), { recursive: true });
  fs.mkdirSync(workspace);
  fs.writeFileSync(path.join(root, "packages/release/ownership-mandatory-set.json"), JSON.stringify({ defaultApps: ["alpha", "beta"], migrationExclusions: { gamma: "excluded" } }));
  if (adoption) fs.writeFileSync(path.join(root, "docs/ADOPTION.md"), [
    "## Scan scope", "", "| App | Present | Manifests read | Parse errors | RightKit pins matched |", "|---|---|---|---|---|",
    "| alpha | yes | 3 | 0 | 12 |", "| delta | **missing** | 0 | 0 | 0 |", "| beta | yes | 1 | 0 | 4 |", "",
  ].join("\n"));
  if (matrix) fs.writeFileSync(path.join(root, "docs/port-matrix.json"), JSON.stringify({ apps: [
    { name: "alpha", present: true }, { name: "beta", present: true }, { name: "gamma", present: false },
  ] }));
  const app = (name) => fs.mkdirSync(path.join(workspace, name));
  return { root, workspace, app, apps: ["alpha", "beta", "delta"] };
}

test("the committed outputs say which apps were present", () => {
  const f = fixture();
  const r = recordedPresentApps(f.root);
  assert.deepEqual([...r.adoption].sort(), ["alpha", "beta"]);
  assert.deepEqual([...r.matrix].sort(), ["alpha", "beta"]);
  assert.deepEqual(recordedPresentApps(fixture({ adoption: false, matrix: false }).root), { adoption: null, matrix: null });
});

test("an app recorded as present and now missing is refused, for each output that reads it", () => {
  const f = fixture(); f.app("alpha");
  const missing = missingApps({ root: f.root, workspace: f.workspace, apps: f.apps });
  assert.deepEqual(missing.map((m) => `${m.app} ${m.output}`).sort(), ["beta docs/ADOPTION.md", "beta port matrix"]);
});

test("apps the committed outputs already recorded as missing may stay missing", () => {
  const f = fixture(); f.app("alpha"); f.app("beta");
  assert.deepEqual(missingApps({ root: f.root, workspace: f.workspace, apps: f.apps }), []);
});

test("with no committed output to compare, every app is needed", () => {
  const f = fixture({ adoption: false, matrix: false }); f.app("alpha"); f.app("beta");
  const missing = missingApps({ root: f.root, workspace: f.workspace, apps: f.apps });
  assert.deepEqual(missing.map((m) => `${m.app} ${m.output}`).sort(), ["delta docs/ADOPTION.md", "gamma port matrix"]);
});

test("an --app-dir that names no directory is refused, and one that does counts as the app", () => {
  const f = fixture(); f.app("alpha");
  const elsewhere = path.join(path.dirname(f.workspace), "beta-elsewhere"); fs.mkdirSync(elsewhere);
  assert.deepEqual(missingApps({ root: f.root, workspace: f.workspace, apps: ["alpha"], appDirs: { beta: elsewhere } }), []);
  const missing = missingApps({ root: f.root, workspace: f.workspace, apps: ["alpha", "beta"], appDirs: { beta: elsewhere, omega: path.join(f.workspace, "nope") } });
  assert.deepEqual(missing.map((m) => `${m.app} ${m.output}`).sort(), ["beta docs/ADOPTION.md", "omega --app-dir"]);
});
