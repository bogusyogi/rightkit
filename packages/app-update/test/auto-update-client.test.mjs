import { test } from "node:test";
import assert from "node:assert/strict";
import { UPDATE_HOST_CONTRACT_VECTORS, createAutoUpdateClient, isUpdateTierEligible } from "../dist/index.js";

test("a host wired with the tier eligibility rule satisfies every shared update-host contract vector", async () => {
  for (const vector of UPDATE_HOST_CONTRACT_VECTORS) {
    const checked = [];
    const downloaded = [];
    const headers = { Authorization: "Bearer check-token", "X-Example-Device": "device-test" };
    const client = createAutoUpdateClient({
      check: async (options) => {
        checked.push(options);
        return {
          version: "0.2.0",
          rawJson: { tier: vector.tier },
          async downloadAndInstall(_onEvent, options) {
            downloaded.push(options);
          },
        };
      },
      isEligible: (tier) => isUpdateTierEligible(tier, () => vector.pro),
      getHeaders: async () => headers,
      getInstallHeaders: async (tier) =>
        tier === "patch" ? undefined : { Authorization: "Bearer signed-pro-token" },
      canInstall: async () => true,
      shouldAutoInstall: async () => false,
    });

    const available = await client.checkOnce();
    assert.deepEqual(available, {
      kind: "available",
      version: "0.2.0",
      tier: vector.tier,
      eligible: vector.eligible,
      ...(!vector.eligible ? { reason: vector.reason } : { reason: "auto_install_off" }),
    });
    assert.deepEqual(checked, [{ headers }]);

    const installed = await client.installAvailable();
    if (vector.eligible) {
      assert.equal(installed.kind, "ready", vector.name);
      // A free patch carries no artifact headers: the check's authorization is never forwarded.
      assert.deepEqual(
        downloaded,
        [vector.tier === "patch" ? { headers: {} } : { headers: { Authorization: "Bearer signed-pro-token" } }],
        vector.name,
      );
    } else {
      assert.deepEqual(installed, available, vector.name);
      assert.deepEqual(downloaded, [], vector.name);
    }
  }
});

test("the Pro nudge shows when the public check has no update", async () => {
  const client = createAutoUpdateClient({
    check: async () => null,
    getProUpdateVersion: async () => "0.2.0",
  });

  assert.deepEqual(await client.checkOnce(), {
    kind: "available",
    version: "0.2.0",
    tier: "update",
    eligible: false,
    reason: "pro_required",
  });
});
