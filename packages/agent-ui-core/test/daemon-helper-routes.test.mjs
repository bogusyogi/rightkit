import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { eventStreamProblems, helperRouteProblems, readDaemonBarrel } from "../scripts/daemon-contract/helper-routes.mjs";
import { HELPER_ROUTES } from "../scripts/daemon-contract/helper-routes.table.mjs";

const src = (file) => fileURLToPath(new URL(`../src/${file}`, import.meta.url));
const daemon = readDaemonBarrel(src("lib/daemon.ts"));
const generated = fs.readFileSync(src("lib/generated/daemon-openapi.ts"), "utf8");

test("the table covers every area of the daemon client", () => {
  assert.deepEqual(Object.keys(HELPER_ROUTES), [
    "coordination-memory", "execution", "governance", "mcp-lsp", "plugin-settings-skills",
    "recipes-local", "runtime", "schedules", "sessions", "specs", "support",
  ]);
});

for (const [area, table] of Object.entries(HELPER_ROUTES)) {
  test(`${area} helpers send their published operation`, () => {
    assert.deepEqual(helperRouteProblems(daemon, generated, table), []);
  });
}

test("only the event stream fetches by itself, with its token in a header", () => {
  assert.deepEqual(eventStreamProblems(daemon), []);
});
