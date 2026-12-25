import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import * as checks from "@rightkit/qa/ui-checks";

test("the built subpath exposes the same checks and uses the package contrast helpers", (t) => {
  assert.deepEqual(Object.keys(checks), [
    "checkA11yContract", "checkContrast", "checkMarkupContract", "checkMotion", "checkOrphanModules", "checkTargetSize",
  ]);
  const appRoot = mkdtempSync(path.join(tmpdir(), "rightkit-qa-ui-checks-"));
  t.after(() => rmSync(appRoot, { recursive: true, force: true }));
  const stylesheet = "tokens.css";
  const run = (fg, bg) => {
    writeFileSync(path.join(appRoot, stylesheet), `@theme {\n  --color-fg: ${fg};\n  --color-bg: ${bg};\n}\n`);
    return checks.checkContrast({ appRoot, stylesheet, pairs: [["color-fg", "color-bg", 4.5, "test pair"]] });
  };
  assert.equal(run("#000", "#fff"), 0);
  assert.equal(run("#777", "#888"), 1);
});
