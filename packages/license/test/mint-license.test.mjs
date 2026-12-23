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

test("a dry run prints the payload for the chosen tier and writes nothing", () => {
  const { status, out } = run([...BASE, "--tier", "household", "--email", "buyer@example.test", "--dry-run"]);
  assert.equal(status, 0);
  assert.match(out, /App\s+: example-app/);
  assert.match(out, /SKU\s+: EX-HOUSEHOLD/);
  assert.match(out, /"seats": 5/);
  assert.match(out, /"appKey": "example-app"/);
  assert.equal(/"updatesDurationDays"/.test(out), false);
});

test("the first listed tier is the default", () => {
  const { status, out } = run([...BASE, "--dry-run"]);
  assert.equal(status, 0);
  assert.match(out, /Tier\s+: personal \(3 devices\)/);
});

test("an update window in days is carried into the payload", () => {
  const { status, out } = run([...BASE, "--updates-days", "730", "--dry-run"]);
  assert.equal(status, 0);
  assert.match(out, /"updatesDurationDays": 730/);
});

test("a product key that is not a suite app key is refused", () => {
  const { status, out } = run(["--product", "Bad Key", "--server", "https://api.example.test", "--tiers", TIERS, "--dry-run"]);
  assert.equal(status, 1);
  assert.match(out, /app key/);
});

test("a plain http server that is not loopback is refused", () => {
  const { status, out } = run(["--product", "example-app", "--server", "http://api.example.test", "--tiers", TIERS, "--dry-run"]);
  assert.equal(status, 1);
  assert.match(out, /must be https/);
});

test("a loopback http server is accepted", () => {
  const { status } = run(["--product", "example-app", "--server", "http://127.0.0.1:8787", "--tiers", TIERS, "--dry-run"]);
  assert.equal(status, 0);
});

test("a server with a path is refused", () => {
  const { status, out } = run(["--product", "example-app", "--server", "https://api.example.test/v1", "--tiers", TIERS, "--dry-run"]);
  assert.equal(status, 1);
  assert.match(out, /origin with no path/);
});

test("a tier list that is not an object, or has a bad seat count or sku, is refused", () => {
  const bad = [
    "[]",
    "not json",
    JSON.stringify({ personal: { seats: 0, sku: "EX-P" } }),
    JSON.stringify({ personal: { seats: 3, sku: "ex-p" } }),
  ];
  for (const tiers of bad) {
    const { status } = run(["--product", "example-app", "--server", "https://api.example.test", "--tiers", tiers, "--dry-run"]);
    assert.equal(status, 1, tiers);
  }
});

test("an unknown tier is refused", () => {
  const { status, out } = run([...BASE, "--tier", "studio", "--dry-run"]);
  assert.equal(status, 1);
  assert.match(out, /unknown tier "studio"/);
});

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
