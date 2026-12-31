import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { daemonContract } from "../scripts/daemon-contract/index.mjs";

const crates = fileURLToPath(new URL("../../../crates/", import.meta.url));
const server = path.join(crates, "rightkit-agent-server");
const split = fs
  .readdirSync(crates)
  .filter((name) => name.startsWith("rightkit-agent-server-") && fs.existsSync(path.join(crates, name, "src")))
  .sort()
  .map((name) => path.join(crates, name));

/** The client carries the routes of every option but these three. */
const OPTIONS = {
  adapt_routes: false,
  membrane_background_review: false,
  peer_teams: false,
  browser_consent_routes: true,
  cloud_workspaces: true,
  guest_shares: true,
  license_status_route: true,
};

function generated(t, crateDirs) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-openapi-client-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const optionTablePath = path.join(dir, "options.rs");
  const table = Object.entries(OPTIONS).map(([name, on]) => `server_option("${name}", host_options::set_a, host_options::a, ${on})`);
  fs.writeFileSync(optionTablePath, table.join("\n"));
  return daemonContract({
    crateDirs,
    optionTablePath,
    generatorName: "scripts/generate-daemon-openapi-client.mjs",
    refreshCommand: "npm run generate:daemon-openapi",
  }).generatedDaemonOpenApiClientSource();
}

test("the generated client is what the server's sources give today", (t) => {
  const kept = fs.readFileSync(new URL("../src/lib/generated/daemon-openapi.ts", import.meta.url), "utf8");
  assert.ok(generated(t, [server, ...split]) === kept.replaceAll("\r\n", "\n"), "src/lib/generated/daemon-openapi.ts is stale: generate it again");
});

test("schemas in the crates split from the server are read", (t) => {
  const count = (source) => Number(source.match(/DAEMON_OPENAPI_REQUEST_SCHEMA_COUNT = (\d+)/)[1]);
  assert.ok(count(generated(t, [server, ...split])) > count(generated(t, [server])));
});
