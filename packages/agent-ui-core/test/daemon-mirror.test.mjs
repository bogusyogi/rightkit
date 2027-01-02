import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { OPERATION_SCHEMAS } from "../scripts/daemon-contract/helper-routes.table.mjs";

const from = (file) => fileURLToPath(new URL(`../${file}`, import.meta.url));
const read = (file) => fs.readFileSync(from(file), "utf8").replace(/\r\n/g, "\n");
const sorted = (values) => [...values].sort();
const duplicates = (values) => values.filter((value, index) => values.indexOf(value) !== index);
const captures = (text, pattern) => [...text.matchAll(pattern)].map((match) => match[1]);

const generated = read("src/lib/generated/daemon-openapi.ts");
const operationsJson = generated.match(/DAEMON_OPENAPI_OPERATIONS = (\[[\s\S]*?\]) as const/)?.[1];
const operations = JSON.parse(operationsJson ?? "[]");

const describesOperations = (operations) => {
  assert.deepEqual(duplicates(operations.map((operation) => `${operation.method} ${operation.path}`)), []);
  assert.deepEqual(duplicates(operations.map((operation) => operation.operationId)), []);
  for (const operation of operations) {
    assert.equal(operation.openapiPath, operation.path, `${operation.operationId} OpenAPI path drifted from its client path`);
    assert.ok(operation.summary, `${operation.operationId} must retain an endpoint summary`);
  }
  const byId = new Map(operations.map((operation) => [operation.operationId, operation]));
  for (const [id, requestSchema, responseSchema] of OPERATION_SCHEMAS) {
    const operation = byId.get(id);
    assert.ok(operation, `missing generated operation ${id}`);
    assert.equal(operation.requestSchema, requestSchema, `${id} request schema drifted`);
    assert.equal(operation.responseSchema, responseSchema, `${id} response schema drifted`);
  }
  assert.equal(byId.get("getWorkspaceTree")?.path, "/workspace/tree", "group-12 macro endpoints must be present in the generated client");
};

test("the generated operations are unique, summarised and carry their schemas", () => {
  assert.ok(operationsJson, "generated daemon client must expose operation metadata");
  describesOperations(operations);
  const [first, ...rest] = operations;
  for (const doctored of [
    [],
    [...operations, first],
    [{ ...first, summary: "" }, ...rest],
    [{ ...first, openapiPath: "/elsewhere" }, ...rest],
    operations.map((operation) => (operation.operationId === "postBots" ? { ...operation, responseSchema: null } : operation)),
  ]) assert.throws(() => describesOperations(doctored), assert.AssertionError);
});

const mirrorsProtocolEvents = (engine, client, web) => {
  const rust = sorted(
    captures(engine, /#\[serde\(rename = "([^"]+)"/g)
      .filter((name) => !name.startsWith("$")),
  );
  assert.ok(rust.length > 0, "expected Rust ProtocolEvent variants");
  const kinds = captures(client, /\$kind:\s*"([^"]+)"/g).filter((kind) => rust.includes(kind));
  assert.deepEqual(sorted(kinds), rust, "ProtocolEvent mirror drifted from Rust");
  const list = web
    .match(/export function protocolEventKinds\(\)[^{]*\{\s*return \[([\s\S]*?)\];?\s*\}/)?.[1];
  assert.ok(list, "expected web protocolEventKinds() list");
  assert.deepEqual(sorted(captures(list, /'([^']+)'/g)), rust, "Web ProtocolEvent mirror drifted from Rust");
};

test("the client and web protocol events mirror the engine's", () => {
  const engine = read("../../crates/rightkit-agent-engine-protocol/src/event/protocol_event.rs");
  const client = read("src/lib/types/protocol-events.ts");
  const web = read("../agent-ui-web/src/contexts/sessionEventFormat.ts");
  mirrorsProtocolEvents(engine, client, web);
  const added = `${engine}\n#[serde(rename = "inventedEvent")]`;
  assert.throws(() => mirrorsProtocolEvents(added, client, web), /ProtocolEvent mirror drifted/);
  assert.throws(() => mirrorsProtocolEvents(engine, client, web.replace("'assistantDelta',", "")), /Web ProtocolEvent/);
  assert.throws(() => mirrorsProtocolEvents("", client, web), /expected Rust ProtocolEvent/);
});

