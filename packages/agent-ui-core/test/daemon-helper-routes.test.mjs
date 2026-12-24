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

test("the scanner reads a helper's body past a typed return and reports each breach", () => {
  const source = `
export async function typed(config: C, filter: { q: string } = { q: "}" }): Promise<{
  rows: string[];
}> {
  return requestDaemonApi(config, "getRows");
}
export async function handMade(config: C): Promise<void> {
  await fetch(new URL("/rows", config.url));
}
`;
  const published = `"operationId": "getRows"`;
  assert.deepEqual(helperRouteProblems(source, published, { required: [["typed", "getRows"]] }), []);
  assert.deepEqual(
    helperRouteProblems(source, published, {
      required: [["handMade", "getRows"], ["absent", "getRows"], ["typed", "postRows"]],
      optional: [["notWritten", "getRows"], ["handMade", "unpublished"]],
    }),
    [
      "handMade must use requestDaemonApi with getRows.",
      "handMade must not hand-construct direct fetch calls.",
      "handMade must not hand-construct a URL.",
      "Missing exported daemon helper absent.",
      "Generated daemon OpenAPI client is missing postRows.",
      "typed must use requestDaemonApi with postRows.",
    ],
  );
});

test("the event stream rule reports a second fetch, a token in the URL and a missing stream", () => {
  const stream = (body) => `export function openEventStream() {\n  ${body}\n}\n`;
  assert.deepEqual(eventStreamProblems(stream("fetch(url, { headers: tokenHeaders(config) });")), []);
  assert.equal(eventStreamProblems(`${stream("fetch(url, { headers: tokenHeaders(config) });")}fetch(other);`).length, 1);
  assert.equal(eventStreamProblems(stream('url.searchParams.set("access_token", token); fetch(url);')).length, 2);
  assert.deepEqual(eventStreamProblems(""), ["Missing openEventStream SSE helper."]);
});
