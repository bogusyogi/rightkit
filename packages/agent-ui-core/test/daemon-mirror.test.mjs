import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { readRouteSchemas, readServedRoutes, readWithIncludes } from "../scripts/daemon-contract/index.mjs";
import { OPERATION_SCHEMAS } from "../scripts/daemon-contract/helper-routes.table.mjs";

const from = (file) => fileURLToPath(new URL(`../${file}`, import.meta.url));
const read = (file) => fs.readFileSync(from(file), "utf8").replace(/\r\n/g, "\n");
const server = "../../crates/rightkit-agent-server";
const sessionRoutes = "../../crates/rightkit-agent-server-session-routes";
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
const optionGated = new Set(
  Object.values(JSON.parse(read(`${server}/data/option-gated-routes.json`)).options)
    .flatMap((option) => option.routes)
    .filter((route) => route.contract)
    .map((route) => `${route.method} ${colon(route.path)}`),
);

const listsManifestRoutes = (manifestRoutes, generatedRoutes, apiContract) => {
  const declaredRoutes = sorted(new Set(manifestRoutes));
  assert.ok(declaredRoutes.length > 0, "expected Rust daemon API endpoint manifest");
  assert.deepEqual(generatedRoutes.filter((route) => !declaredRoutes.includes(route)), []);
  assert.deepEqual(declaredRoutes.filter((route) => !generatedRoutes.includes(route) && !optionGated.has(route)), []);
  assert.deepEqual(duplicates(manifestRoutes), []);
  assert.deepEqual(duplicates(generatedRoutes), []);
  assert.match(apiContract, /DAEMON_OPENAPI_OPERATIONS\.map/);
};

test("every served daemon route has a contract or a host option and its request schema follows its handler", () => {
  const { served, published, optionGatedUnlisted, requestSchemas } = readServedRoutes({
    crate: from(server),
    lockPath: from("../../Cargo.lock"),
  });
  assert.deepEqual(
    sorted(served.map(({ key }) => key)),
    sorted([...published, ...optionGatedUnlisted.map(({ key }) => key)]),
  );
  assert.deepEqual(requestSchemas.AddPermissionRule, {
    required: ["pattern", "effect"],
    closedProperties: ["effect", "pattern"],
  });
});

test("the generated client lists the routes of the Rust endpoint manifest", () => {
  const apiContract = read("src/lib/api-contract.ts");
  listsManifestRoutes(manifestRoutes, generatedRoutes, apiContract);
  for (const inputs of [
    [[], generatedRoutes, apiContract],
    [manifestRoutes, [...generatedRoutes, "GET /invented"], apiContract],
    [[...manifestRoutes, "GET /unlisted"], generatedRoutes, apiContract],
    [[...manifestRoutes, manifestRoutes[0]], generatedRoutes, apiContract],
    [manifestRoutes, [...generatedRoutes, generatedRoutes[0]], apiContract],
    [manifestRoutes, generatedRoutes, ""],
  ]) assert.throws(() => listsManifestRoutes(...inputs), assert.AssertionError);
});

const coversSchemas = (contract, generatedRoutes) => {
  const delegated = (route) => {
    const target = route.slice(route.indexOf(" ") + 1);
    return target === "/tasks" || target === "/lsp" || [
      "/runtime/", "/run-changes/", "/sessions", "/triggers", "/plugins", "/skills", "/mcp", "/specs", "/schedules",
      "/bots", "/workspace/", "/delivery/", "/environments", "/attention/", "/cloud-workspaces", "/forges",
    ].some((prefix) => target.startsWith(prefix));
  };
  const covered = (name) => {
    const body = contract.match(new RegExp(`fn ${name}\\([^]*?\\n}\\n`))?.[0];
    assert.ok(body, `expected ${name}()`);
    return new Set([...body.matchAll(/\("([a-z]+)",\s*"([^"]+)"\)/g)].map((match) => `${match[1].toUpperCase()} ${colon(match[2])}`));
  };
  const responses = covered("openapi_response_schema");
  const requests = covered("openapi_request_schema");
  // The CLI provider responses are reached by a prefix guard into their own file.
  assert.match(contract, /cli_provider_response_schema\(method, path\)/);
  const cli = read(`${server}/src/api_contract/cli_provider_schemas.rs`);
  for (const { method, path: target } of readRouteSchemas(cli, "cli_provider_response_schema")) {
    responses.add(`${method} ${colon(target)}`);
  }
  assert.deepEqual(generatedRoutes.filter((route) => !responses.has(route) && !delegated(route)), []);
  assert.deepEqual(
    generatedRoutes.filter((route) => /^(POST|PUT|PATCH) /.test(route) && !requests.has(route) && !delegated(route)),
    [],
  );
};

test("every route has direct or delegated OpenAPI schema coverage", () => {
  coversSchemas(contract, generatedRoutes);
  assert.throws(() => coversSchemas(contract, [...generatedRoutes, "GET /uncovered"]), assert.AssertionError);
  assert.throws(() => coversSchemas(contract, [...generatedRoutes, "POST /uncovered"]), assert.AssertionError);
  assert.throws(() => coversSchemas("", generatedRoutes), assert.AssertionError);
});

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

const mirrorsSessionRows = (handler, daemonRow, types) => {
  assert.match(handler, /row\["preview"\]\s*=/);
  assert.match(handler, /"preview":\s*stored_previews/);
  for (const field of ["chatState", "goal", "account"]) assert.match(handler, new RegExp(`row\\["${field}"\\]\\s*=`));
  const live = daemonRow
    .match(/fn session_row\(s: &LiveSession\) -> serde_json::Value \{([\s\S]*?)\n\}/)?.[1];
  assert.ok(live, "expected daemon session_row() helper");
  const row = types.match(/export interface SessionRow \{([\s\S]*?)\n\}/)?.[1];
  assert.ok(row, "expected the SessionRow interface");
  assert.deepEqual(
    sorted(captures(row, /^\s*([A-Za-z][A-Za-z0-9]*)\??:/gm)),
    sorted(new Set([...captures(live, /"([A-Za-z][A-Za-z0-9]*)"\s*:/g), "status", "preview", "chatState", "goal", "account"])),
    "SessionRow mirror drifted from daemon session rows",
  );
};

test("SessionRow mirrors the rows the daemon session list sends", () => {
  const handler = read(`${sessionRoutes}/src/api_sessions/lifecycle/fork_session_request.rs`);
  const daemonRow = read(`${sessionRoutes}/src/api_session_config_messages_title.rs`);
  const types = read("src/lib/types/sessions-tools.ts");
  mirrorsSessionRows(handler, daemonRow, types);
  const extra = types.replace("export interface SessionRow {", "export interface SessionRow {\n  invented?: string;");
  assert.throws(() => mirrorsSessionRows(handler, daemonRow, extra), /SessionRow mirror drifted/);
  assert.throws(() => mirrorsSessionRows("", daemonRow, types), assert.AssertionError);
});
