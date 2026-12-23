import "./test-support/real-home-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { HOLDING_MARKER, knownHoldingBases, purgeHoldings } from "./disk-policy.mjs";

const shipped = JSON.parse(fs.readFileSync(new URL("./disk-policy.json", import.meta.url), "utf8"));

test("a policy that names only a scratch folder reaches no holding folder of the host", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-holding-"));
  try {
    const named = path.join(root, "named"), other = path.join(root, "other");
    for (const base of [named, other]) {
      fs.mkdirSync(path.join(base, "2026-01-01"), { recursive: true });
      fs.writeFileSync(path.join(base, HOLDING_MARKER), "");
    }
    const key = process.platform === "win32" ? "win" : "mac";
    const policy = { holdingDays: 1, holding: { [key]: [{ prefix: root, path: named }] } };
    const platform = key === "win" ? "win32" : "darwin";
    assert.deepEqual(knownHoldingBases({ policy, platform }), [named]);
    const { results } = purgeHoldings({ policy, platform, now: Date.now() + 10 * 86400_000 });
    assert.deepEqual(results.map((r) => r.path), [path.join(named, "2026-01-01")]);
    assert.equal(fs.existsSync(path.join(other, "2026-01-01")), true);
    assert.deepEqual(knownHoldingBases({ policy: {}, platform }), []);
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});

test("the shipped policy still names every holding folder the cleanup fills on the Mac and the Dell", () => {
  const mac = knownHoldingBases({ policy: shipped, platform: "darwin", env: {}, home: "/Users/a" });
  assert.deepEqual(mac.sort(), ["/Users/a/.rightkit-swept", "/Volumes/D/.rightkit-swept"]);
  const win = knownHoldingBases({ policy: shipped, platform: "win32", env: { LOCALAPPDATA: "C:\\Users\\a\\AppData\\Local" }, home: "C:\\Users\\a" });
  assert.equal(win.length, 2);
  assert.ok(win.some((p) => /^D:/.test(p)) && win.some((p) => /^C:/.test(p)), win.join(", "));
});
