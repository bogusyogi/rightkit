import { test } from "node:test";
import assert from "node:assert/strict";
import { DAEMON_ROUTE_PREFIXES } from "../dist/lib/daemon/routePrefixes.js";
import { DAEMON_OPENAPI_OPERATIONS } from "../dist/lib/generated/daemon-openapi.js";

test("every declared route sits under one of the prefixes, and none forwards everything", () => {
  for (const { path } of DAEMON_OPENAPI_OPERATIONS) {
    assert.ok(DAEMON_ROUTE_PREFIXES.some((prefix) => path === prefix || path.startsWith(`${prefix}/`)), path);
  }
  assert.ok(!DAEMON_ROUTE_PREFIXES.includes("/"));
  assert.equal(new Set(DAEMON_ROUTE_PREFIXES).size, DAEMON_ROUTE_PREFIXES.length);
});
