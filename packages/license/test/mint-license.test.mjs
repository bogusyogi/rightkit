import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("../scripts/mint-license.mjs", import.meta.url));
const TIERS = JSON.stringify({
  personal: { seats: 3, sku: "EX-PERSONAL" },
  household: { seats: 5, sku: "EX-HOUSEHOLD" },
});
const BASE = ["--product", "example-app", "--server", "https://api.example.test", "--tiers", TIERS];
const TOKEN = "test-admin-token-value-7f3a";

function run(args, env = {}) {
  const result = spawnSync(process.execPath, [SCRIPT, ...args], {
    encoding: "utf8",
    env: { PATH: process.env.PATH, ...env },
    timeout: 20_000,
  });
  return { status: result.status, out: `${result.stdout}${result.stderr}` };
}

test("a real mint needs the admin token, and the token is never printed", () => {
  const missing = run([...BASE, "--email", "buyer@example.test"], {});
  assert.equal(missing.status, 1);
  assert.match(missing.out, /RIGHTAPPS_ADMIN_TOKEN is required/);

  // The server is a closed loopback port, so the request fails; the token must not appear in any output.
  const unreachable = run(
    ["--product", "example-app", "--server", "http://127.0.0.1:1", "--tiers", TIERS, "--email", "buyer@example.test"],
    { RIGHTAPPS_ADMIN_TOKEN: TOKEN },
  );
  assert.notEqual(unreachable.status, 0);
  assert.equal(unreachable.out.includes(TOKEN), false);
});
