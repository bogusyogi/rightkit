import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("../scripts/mint-license.mjs", import.meta.url));
const TIERS = JSON.stringify({
  personal: { seats: 3, sku: "EX-PERSONAL" },
  household: { seats: 5, sku: "EX-HOUSEHOLD" },
});

function run(args, env = {}) {
  const result = spawnSync(process.execPath, [SCRIPT, ...args], {
    encoding: "utf8",
    env: { PATH: process.env.PATH, ...env },
    timeout: 20_000,
  });
  return { status: result.status, out: `${result.stdout}${result.stderr}` };
}

test("a real mint needs the admin token", () => {
  // No network: the script refuses before any request when the token is absent.
  const missing = run(["--product", "example-app", "--server", "https://api.example.test", "--tiers", TIERS, "--email", "buyer@example.test"], {});
  assert.equal(missing.status, 1);
  assert.match(missing.out, /RIGHTAPPS_ADMIN_TOKEN is required/);
});
