import { test } from "node:test";
import assert from "node:assert/strict";
import { createLicensedUpdater } from "../dist/index.js";

function updater({ licensed = true } = {}) {
  const seen = { refreshed: 0, installed: 0, relaunched: 0 };
  const flow = createLicensedUpdater({
    check: async () => ({
      version: "0.2.0",
      rawJson: { tier: "update" },
      downloadAndInstall: async () => { seen.installed += 1; },
    }),
    loadLicense: async () => ({ licensed }),
    isLicensed: (license) => license.licensed,
    refreshLicense: async () => { seen.refreshed += 1; },
    relaunch: async () => { seen.relaunched += 1; },
    notCheckedMessage: "check first",
  });
  return { flow, seen };
}

test("an unlicensed feature update is not kept for install", async () => {
  const { flow, seen } = updater({ licensed: false });
  const status = await flow.check();
  assert.equal(status.eligible, false);
  assert.equal((await flow.install()).kind, "error");
  assert.deepEqual(seen, { refreshed: 0, installed: 0, relaunched: 0 });
});
