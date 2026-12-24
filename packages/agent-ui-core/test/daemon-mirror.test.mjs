import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { readWithIncludes } from "../scripts/daemon-contract/index.mjs";
import { OPERATION_SCHEMAS } from "../scripts/daemon-contract/helper-routes.table.mjs";

const from = (file) => fileURLToPath(new URL(`../${file}`, import.meta.url));
const read = (file) => fs.readFileSync(from(file), "utf8").replace(/\r\n/g, "\n");
const server = "../../crates/rightkit-agent-server";
const colon = (value) => value.replace(/\{([A-Za-z_][A-Za-z0-9_]*)\}/g, ":$1");
const sorted = (values) => [...values].sort();
const duplicates = (values) => values.filter((value, index) => values.indexOf(value) !== index);
const captures = (text, pattern) => [...text.matchAll(pattern)].map((match) => match[1]);

const generated = read("src/lib/generated/daemon-openapi.ts");
const operationsJson = generated.match(/DAEMON_OPENAPI_OPERATIONS = (\[[\s\S]*?\]) as const/)?.[1];
const operations = JSON.parse(operationsJson ?? "[]");
const generatedRoutes = sorted(operations.map((operation) => `${operation.method} ${colon(operation.path)}`));

const contract = readWithIncludes(from(`${server}/src/api_contract.rs`)).replace(/\r\n/g, "\n");
const manifestRoutes = [
  ...contract.matchAll(/ApiEndpoint\s*\{\s*method:\s*"([^"]+)",\s*path:\s*"([^"]+)",/g),
  ...contract.matchAll(/endpoint!\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,/g),
].map((match) => `${match[1]} ${colon(match[2])}`);
const declaredRoutes = sorted(new Set(manifestRoutes));
const optionGated = new Set(
  Object.values(JSON.parse(read(`${server}/data/option-gated-routes.json`)).options)
    .flatMap((option) => option.routes)
    .filter((route) => route.contract)
    .map((route) => `${route.method} ${colon(route.path)}`),
);

test("the generated client lists the routes of the Rust endpoint manifest", () => {
  assert.ok(declaredRoutes.length > 0, "expected Rust daemon API endpoint manifest");
  assert.deepEqual(generatedRoutes.filter((route) => !declaredRoutes.includes(route)), []);
  assert.deepEqual(declaredRoutes.filter((route) => !generatedRoutes.includes(route) && !optionGated.has(route)), []);
  assert.deepEqual(duplicates(manifestRoutes), []);
  assert.deepEqual(duplicates(generatedRoutes), []);
  assert.match(read("src/lib/api-contract.ts"), /DAEMON_OPENAPI_OPERATIONS\.map/);
});

test("every route has direct or delegated OpenAPI schema coverage", () => {
  const delegated = (route) => {
    const target = route.slice(route.indexOf(" ") + 1);
    return target === "/tasks" || target === "/lsp" || [
      "/runtime/", "/run-changes/", "/sessions", "/triggers", "/plugins", "/skills", "/mcp", "/specs", "/schedules",
      "/bots", "/workspace/", "/delivery/", "/environments", "/attention/", "/cloud-workspaces", "/forges",
    ].some((prefix) => target.startsWith(prefix));
  };
  const covered = (name, next) => {
    const body = contract.match(new RegExp(`fn ${name}[^]*?\\n}\\s*\\nfn ${next}`))?.[0];
    assert.ok(body, `expected ${name}() before ${next}()`);
    return new Set([...body.matchAll(/\("([a-z]+)",\s*"([^"]+)"\)/g)].map((match) => `${match[1].toUpperCase()} ${colon(match[2])}`));
  };
  const responses = covered("openapi_response_schema", "openapi_path");
  const requests = covered("openapi_request_schema", "openapi_response_schema");
  assert.deepEqual(generatedRoutes.filter((route) => !responses.has(route) && !delegated(route)), []);
  assert.deepEqual(
    generatedRoutes.filter((route) => /^(POST|PUT|PATCH) /.test(route) && !requests.has(route) && !delegated(route)),
    [],
  );
});

test("the generated operations are unique, summarised and carry their schemas", () => {
  assert.ok(operationsJson, "generated daemon client must expose operation metadata");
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
});

test("the client and web protocol events mirror the engine's", () => {
  const rust = sorted(
    captures(read("../../crates/rightkit-agent-engine-protocol/src/event/protocol_event.rs"), /#\[serde\(rename = "([^"]+)"/g)
      .filter((name) => !name.startsWith("$")),
  );
  assert.ok(rust.length > 0, "expected Rust ProtocolEvent variants");
  const client = captures(read("src/lib/types/protocol-events.ts"), /\$kind:\s*"([^"]+)"/g).filter((kind) => rust.includes(kind));
  assert.deepEqual(sorted(client), rust, "ProtocolEvent mirror drifted from Rust");
  const list = read("../agent-ui-web/src/contexts/sessionEventFormat.ts")
    .match(/export function protocolEventKinds\(\)[^{]*\{\s*return \[([\s\S]*?)\];?\s*\}/)?.[1];
  assert.ok(list, "expected web protocolEventKinds() list");
  assert.deepEqual(sorted(captures(list, /'([^']+)'/g)), rust, "Web ProtocolEvent mirror drifted from Rust");
});

test("SessionRow mirrors the rows the daemon session list sends", () => {
  const handler = read(`${server}/src/api_sessions/lifecycle.rs`);
  assert.match(handler, /row\["preview"\]\s*=/);
  assert.match(handler, /"preview":\s*stored_previews/);
  for (const field of ["chatState", "goal", "account"]) assert.match(handler, new RegExp(`row\\["${field}"\\]\\s*=`));
  const live = read(`${server}/src/api_session_config_messages_title.rs`)
    .match(/fn session_row\(s: &LiveSession\) -> serde_json::Value \{([\s\S]*?)\n\}/)?.[1];
  assert.ok(live, "expected daemon session_row() helper");
  const row = read("src/lib/types/sessions-tools.ts").match(/export interface SessionRow \{([\s\S]*?)\n\}/)?.[1];
  assert.ok(row, "expected the SessionRow interface");
  assert.deepEqual(
    sorted(captures(row, /^\s*([A-Za-z][A-Za-z0-9]*)\??:/gm)),
    sorted(new Set([...captures(live, /"([A-Za-z][A-Za-z0-9]*)"\s*:/g), "status", "preview", "chatState", "goal", "account"])),
    "SessionRow mirror drifted from daemon session rows",
  );
});
