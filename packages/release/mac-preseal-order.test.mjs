import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";

// release.mjs runs its Mac path at top level; a `let` read by runMacPreSealBeforeNotarize must be declared before the first call (TDZ).
test("macPreSealRan is declared before the first runMacPreSealBeforeNotarize call", () => {
  const lines = fs.readFileSync(new URL("./release.mjs", import.meta.url), "utf8").split("\n");
  const declared = lines.findIndex((l) => /^let macPreSealRan\b/.test(l));
  const firstCall = lines.findIndex((l) => /runMacPreSealBeforeNotarize\(/.test(l) && !/^function /.test(l.trim()));
  assert.ok(declared >= 0, "macPreSealRan is declared at top level");
  assert.ok(firstCall >= 0, "runMacPreSealBeforeNotarize is called");
  assert.ok(declared < firstCall, `declared at line ${declared + 1}, first called at line ${firstCall + 1}`);
});
