import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { optionRemovedRoutes, routeKey, withoutOptionRemovedRoutes } from "./options.mjs";
import { readRouteSchemas, renderResponseTypes } from "./response-types.mjs";

function read(filePath) {
  return fs.readFileSync(filePath, "utf8");
}

export function readWithIncludes(filePath, seen = new Set()) {
  const resolved = path.resolve(filePath);
  if (seen.has(resolved)) return "";
  seen.add(resolved);
  const dir = path.dirname(resolved);
  return read(resolved)
    .replace(/include!\(\s*"([^"]+)"\s*\)\s*;?/g, (_match, includePath) =>
      readWithIncludes(path.join(dir, includePath), seen),
    )
    .replace(
      /#\[path\s*=\s*"([^"]+)"\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*;/g,
      (_match, modPath) => readWithIncludes(path.join(dir, modPath), seen),
    );
}

function endpointOperationId(method, pathValue) {
  const slug = pathValue
    .replace(/^\/+/, "")
    .replace(/\.well-known/g, "well-known")
    .replace(/:([A-Za-z_][A-Za-z0-9_]*)/g, "by-$1")
    .replace(/\{([A-Za-z_][A-Za-z0-9_]*)\}/g, "by-$1")
    .replace(/[^A-Za-z0-9]+/g, " ")
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .map((part) => part[0].toUpperCase() + part.slice(1))
    .join("");
  return `${method.toLowerCase()}${slug || "Root"}`;
}

function schemaName(schemaFunction) {
  if (!schemaFunction) return null;
  const bare = schemaFunction.split("::").at(-1).replace(/\(\)$/, "");
  return bare
    .replace(/_schema$/, "")
    .split("_")
    .filter(Boolean)
    .map((part) => (part === "otel" ? "OTel" : part[0].toUpperCase() + part.slice(1)))
    .join("");
}

function normalizePath(pathValue) {
  return pathValue.replace(/:([A-Za-z_][A-Za-z0-9_]*)/g, "{$1}");
}

function canonicalPath(pathValue) {
  return pathValue.replace(/\{([A-Za-z_][A-Za-z0-9_]*)\}/g, ":$1");
}

function extractEndpoints(source) {
  const direct = [
    ...source.matchAll(
      /ApiEndpoint\s*\{\s*method:\s*"([^"]+)",\s*path:\s*"([^"]+)",\s*summary:\s*"([^"]+)",\s*\},?/g,
    ),
  ].map((match) => ({
    method: match[1],
    path: match[2],
    summary: match[3],
  }));
  const macro = [
    ...source.matchAll(/endpoint!\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)/g),
  ].map((match) => ({
    method: match[1],
    path: match[2],
    summary: match[3],
  }));
  const providerAuth = [
    ["GET", "/provider-auth/{provider}", "Read provider auth status"],
    ["POST", "/provider-auth/{provider}/login", "Start provider OAuth login"],
    [
      "POST",
      "/provider-auth/{provider}/login/{challenge}/submit",
      "Submit provider OAuth callback or device code",
    ],
    ["DELETE", "/provider-auth/{provider}", "Log out provider auth"],
  ].map(([method, path, summary]) => ({ method, path, summary }));
  const seen = new Set();
  return [...direct, ...macro, ...providerAuth.filter(({ path }) => source.includes(path))].filter(
    ({ method, path }) => {
      const key = `${method} ${path}`;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    },
  );
}

function extractDirectSchemas(source, functionName) {
  const bodyMatch = source.match(
    new RegExp(
      `fn ${functionName}\\(method: &str, path: &str\\) -> Option<Value> \\{([\\s\\S]*?)\\n\\}`,
    ),
  );
  if (!bodyMatch) {
    throw new Error(`expected ${functionName} in api_contract.rs`);
  }

  const entries = new Map();
  const body = bodyMatch[1];
  for (const match of body.matchAll(
    /\("([a-z]+)",\s*"([^"]+)"\)(?:\s*\|\s*\("([a-z]+)",\s*"([^"]+)"\))*\s*=>\s*(?:\{\s*)?Some\((crate::[A-Za-z0-9_:]+_schema\(\)|[A-Za-z0-9_]+_schema\(\))/g,
  )) {
    const schema = schemaName(match[5]);
    const tupleSource = match[0].slice(0, match[0].indexOf("=>"));
    for (const tuple of tupleSource.matchAll(/\("([a-z]+)",\s*"([^"]+)"\)/g)) {
      entries.set(`${tuple[1].toUpperCase()} ${canonicalPath(tuple[2])}`, schema);
    }
  }
  return entries;
}

function extractTestSchemaRefs(source, requestOrResponse) {
  const entries = new Map();
  const assertions = source.matchAll(
    /assert_eq!\(\s*json\["paths"\]\["([^"]+)"\]\["([a-z]+)"\]([\s\S]*?)\n\s*\);/g,
  );
  for (const assertion of assertions) {
    const tail = assertion[3];
    const isTarget =
      requestOrResponse === "request"
        ? tail.includes('["requestBody"]')
        : /\["responses"\]\["2\d\d"\]/.test(tail);
    if (!isTarget) continue;
    const schema = tail.match(/"#\/components\/schemas\/([^"]+)"/)?.[1];
    if (!schema) continue;
    entries.set(`${assertion[2].toUpperCase()} ${canonicalPath(assertion[1])}`, schema);
  }
  return entries;
}

function rustSourceFiles(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...rustSourceFiles(full));
    else if (entry.name.endsWith(".rs")) out.push(full);
  }
  return out;
}

/**
 * `hostGatedExtras` names, as "METHOD /path", routes this host's options remove that the generated
 * client still carries. A name the options do not remove is an error, so the list cannot go stale.
 * `crateDirs` names the folders of the server crate and of the crates split from it; without it Cargo
 * is asked for those that `manifestPath` locks.
 */
export function daemonContract({ manifestPath, optionTablePath, generatorName, refreshCommand, hostGatedExtras = [], crateDirs }) {
  let serverCrates = null;
  function serverCrateDirs() {
    if (serverCrates) return serverCrates;
    if (crateDirs) return (serverCrates = crateDirs);
    const metadata = JSON.parse(
      execFileSync(
        "cargo",
        ["metadata", "--format-version", "1", "--locked", "--manifest-path", manifestPath],
        { encoding: "utf8", maxBuffer: 1 << 28 },
      ),
    );
    const dirs = (own) => metadata.packages.filter((pkg) => own(pkg.name)).map((pkg) => path.dirname(pkg.manifest_path));
    const server = dirs((name) => name === "rightkit-agent-server");
    if (server.length === 0) throw new Error("expected rightkit-agent-server in the engine lock");
    serverCrates = [server[0], ...dirs((name) => name.startsWith("rightkit-agent-server-")).sort()];
    return serverCrates;
  }

  function serverCrateDir() {
    return serverCrateDirs()[0];
  }

  /** Handlers live in the split crates, and their schemas with them. */
  function serverSources() {
    return serverCrateDirs().flatMap((dir) => rustSourceFiles(path.join(dir, "src")));
  }

  function contractPath() {
    return path.join(serverCrateDir(), "src", "api_contract.rs");
  }

  let refHelpers = null;
  function schemaRefHelpers() {
    if (refHelpers) return refHelpers;
    refHelpers = new Map();
    for (const file of serverSources()) {
      for (const match of read(file).matchAll(
        /fn (\w+)\(\) -> Value \{\s*json!\(\{\s*"\$ref":\s*"#\/components\/schemas\/([^"]+)"\s*\}\)\s*\}/g,
      )) {
        refHelpers.set(match[1], match[2]);
      }
    }
    return refHelpers;
  }

  function extractDelegatedRefs(requestOrResponse) {
    const entries = new Map();
    const helpers = schemaRefHelpers();
    const fnPattern = new RegExp(
      `fn \\w+_openapi_${requestOrResponse}_schema\\(method: &str, path: &str\\) -> Option<Value> \\{([\\s\\S]*?)\\n\\}`,
      "g",
    );
    for (const file of serverSources()) {
      for (const fn of read(file).matchAll(fnPattern)) {
        for (const arm of fn[1].matchAll(
          /((?:\("[a-z]+",\s*"[^"]+"\)\s*\|?\s*)+)=>\s*\{?\s*Some\((?:json!\(\{\s*"\$ref":\s*"#\/components\/schemas\/([^"]+)"|\w+_schema_ref\(\s*"([^"]+)"\s*\)|(?:[\w:]+::)?(\w+)\(\)\))/g,
        )) {
          const schema = arm[2] ?? arm[3] ?? helpers.get(arm[4]);
          if (!schema) continue;
          for (const tuple of arm[1].matchAll(/\("([a-z]+)",\s*"([^"]+)"\)/g)) {
            entries.set(`${tuple[1].toUpperCase()} ${canonicalPath(tuple[2])}`, schema);
          }
        }
      }
    }
    return entries;
  }

  function namedResponseRoutes() {
    return readRouteSchemas(
      read(path.join(path.dirname(contractPath()), "api_contract", "cli_provider_schemas.rs")),
      "cli_provider_response_schema",
    );
  }

  function removedRoutes() {
    const removed = optionRemovedRoutes(serverCrateDir(), optionTablePath);
    for (const name of hostGatedExtras) {
      const [method, pathValue] = name.split(" ");
      if (!removed.delete(routeKey(method, pathValue))) {
        throw new Error(`host-gated extra ${name} is not a route the host's options remove`);
      }
    }
    return removed;
  }

  function collectOperations(source) {
    const requestSchemas = new Map([
      ...extractDelegatedRefs("request"),
      ...extractDirectSchemas(source, "openapi_request_schema"),
      ...extractTestSchemaRefs(source, "request"),
    ]);
    const responseSchemas = new Map([
      ...extractDelegatedRefs("response"),
      ...extractDirectSchemas(source, "openapi_response_schema"),
      ...extractTestSchemaRefs(source, "response"),
      ...namedResponseRoutes().map((route) => [`${route.method} ${canonicalPath(route.path)}`, route.schema.title]),
    ]);

    const endpoints = withoutOptionRemovedRoutes(
      extractEndpoints(source),
      (endpoint) => routeKey(endpoint.method, endpoint.path),
      removedRoutes(),
      "rightkit-agent-server api_contract",
    );
    const seenOperationIds = new Set();
    return endpoints.map((endpoint) => {
      const key = `${endpoint.method} ${canonicalPath(endpoint.path)}`;
      let operationId = endpointOperationId(endpoint.method, endpoint.path);
      if (seenOperationIds.has(operationId)) {
        operationId = `${operationId}${seenOperationIds.size + 1}`;
      }
      seenOperationIds.add(operationId);
      return {
        ...endpoint,
        openapiPath: normalizePath(endpoint.path),
        operationId,
        requestSchema: requestSchemas.get(key) ?? null,
        responseSchema: responseSchemas.get(key) ?? null,
      };
    });
  }

  function render(operations) {
    const typedResponses = namedResponseRoutes().flatMap((route) => {
      const operation = operations.find(
        (candidate) => candidate.method === route.method && canonicalPath(candidate.path) === canonicalPath(route.path),
      );
      return operation ? [{ operationId: operation.operationId, schema: route.schema }] : [];
    });
    const countWithRequest = operations.filter((op) => op.requestSchema).length;
    const countWithResponse = operations.filter((op) => op.responseSchema).length;
    return `// Generated by ${generatorName} from rightkit-agent-server src/api_contract.rs.
// Do not edit by hand. Run \`${refreshCommand}\` to refresh.

export type DaemonHttpMethod = "DELETE" | "GET" | "PATCH" | "POST" | "PUT";

export interface DaemonOpenApiOperation {
  method: DaemonHttpMethod;
  path: string;
  openapiPath: string;
  operationId: string;
  summary: string;
  requestSchema: string | null;
  responseSchema: string | null;
}

export interface DaemonApiConfig {
  url: string;
  token?: string;
}

export interface DaemonApiRequestOptions<TBody = unknown> {
  body?: TBody;
  pathParams?: Record<string, string | number>;
  query?: Record<string, string | number | boolean | null | undefined>;
  headers?: HeadersInit;
  /** Deadline in milliseconds for the whole call, body read included. Unset uses DAEMON_REQUEST_DEFAULT_TIMEOUT_MS. */
  timeoutMs?: number;
  /** Caller cancellation. An abort rejects the call with the fetch AbortError. */
  signal?: AbortSignal;
}

export type DaemonApiOperationId =
${operations.map((op) => `  | "${op.operationId}"`).join("\n")};

export const DAEMON_OPENAPI_GENERATED_AT = "source:rightkit-agent-server/src/api_contract.rs" as const;
export const DAEMON_OPENAPI_OPERATION_COUNT = ${operations.length} as const;
export const DAEMON_OPENAPI_REQUEST_SCHEMA_COUNT = ${countWithRequest} as const;
export const DAEMON_OPENAPI_RESPONSE_SCHEMA_COUNT = ${countWithResponse} as const;

export const DAEMON_OPENAPI_OPERATIONS = ${JSON.stringify(operations, null, 2)} as const satisfies readonly DaemonOpenApiOperation[];

export const DAEMON_OPENAPI_OPERATIONS_BY_ID = Object.fromEntries(
  DAEMON_OPENAPI_OPERATIONS.map((operation) => [operation.operationId, operation]),
) as Record<DaemonApiOperationId, DaemonOpenApiOperation>;

${renderResponseTypes(typedResponses)}

export function buildDaemonApiPath(
  operation: Pick<DaemonOpenApiOperation, "path">,
  pathParams: Record<string, string | number> = {},
): string {
  return operation.path.replace(/:([A-Za-z_][A-Za-z0-9_]*)|[{]([A-Za-z_][A-Za-z0-9_]*)[}]/g, (_, colonKey: string, braceKey: string) => {
    const key = colonKey ?? braceKey;
    const value = pathParams[key];
    if (value === undefined) {
      throw new Error(\`missing daemon API path param: \${key}\`);
    }
    return encodeURIComponent(String(value));
  });
}

/** Default deadline for every requestDaemonApi call, in milliseconds. null (as shipped) means no deadline; set a number and regenerate to turn it on. SSE event streams must not be called through requestDaemonApi. */
export const DAEMON_REQUEST_DEFAULT_TIMEOUT_MS: number | null = null;

/** A non-2xx daemon answer. Callers classify it by the numeric \`status\`, never by the message text. */
export class DaemonApiError extends Error {
  readonly status: number;
  readonly operationId: string;
  constructor(operationId: string, status: number, detail: string) {
    super(detail ? \`\${operationId} failed: \${status} — \${detail}\` : \`\${operationId} failed: \${status}\`);
    this.name = "DaemonApiError";
    this.status = status;
    this.operationId = operationId;
  }
}

export async function requestDaemonApi<TResponse = unknown, TBody = unknown>(
  config: DaemonApiConfig,
  operationId: DaemonApiOperationId,
  options: DaemonApiRequestOptions<TBody> = {},
): Promise<TResponse> {
  const operation = DAEMON_OPENAPI_OPERATIONS_BY_ID[operationId];
  const baseUrl = config.url.replace(/\\/+$/, "");
  const url = new URL(\`\${baseUrl}\${buildDaemonApiPath(operation, options.pathParams)}\`);
  for (const [key, value] of Object.entries(options.query ?? {})) {
    if (value !== null && value !== undefined) {
      url.searchParams.set(key, String(value));
    }
  }
  const headers = new Headers(options.headers);
  if (config.token && !headers.has("authorization")) {
    headers.set("authorization", \`Bearer \${config.token}\`);
  }
  const init: RequestInit = {
    method: operation.method,
    headers,
  };
  if (options.body !== undefined) {
    if (!headers.has("content-type")) {
      headers.set("content-type", "application/json");
    }
    init.body = JSON.stringify(options.body);
  }
  const deadlineMs = options.timeoutMs ?? DAEMON_REQUEST_DEFAULT_TIMEOUT_MS;
  const controller = new AbortController();
  let timedOut = false;
  const abortFromCaller = () => controller.abort();
  if (options.signal?.aborted) {
    controller.abort();
  } else {
    options.signal?.addEventListener("abort", abortFromCaller, { once: true });
  }
  // The deadline covers the body read as well as the headers.
  let timer: ReturnType<typeof setTimeout> | null = null;
  if (deadlineMs !== null) {
    timer = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, deadlineMs);
  }
  init.signal = controller.signal;
  try {
    const response = await fetch(url, init);
    if (!response.ok) {
      // The daemon explains its own failures in the body (e.g. a provider key
      // the OS keychain refused, and why). Dropping it left the UI saying only
      // "the local engine returned an error", which is indistinguishable from
      // every other 500 and sent one debugging session chasing the wrong cause.
      let detail = "";
      try {
        const body = await response.text();
        if (body) {
          const parsed = JSON.parse(body);
          detail = String(parsed?.message ?? parsed?.reason ?? parsed?.error ?? parsed?.detail ?? parsed?.code ?? "").trim();
        }
      } catch {
        /* a non-JSON or unreadable body just means no detail to add */
      }
      throw new DaemonApiError(operation.operationId, response.status, detail);
    }
    if (response.status === 204) {
      return undefined as TResponse;
    }
    return (await response.json()) as TResponse;
  } catch (error) {
    if (timedOut) {
      // Status 0: no HTTP answer arrived before the deadline.
      throw new DaemonApiError(operation.operationId, 0, \`no answer within \${deadlineMs} ms\`);
    }
    throw error;
  } finally {
    if (timer !== null) clearTimeout(timer);
    options.signal?.removeEventListener("abort", abortFromCaller);
  }
}
`;
  }

  function generatedDaemonOpenApiClientSource() {
    return render(collectOperations(readWithIncludes(contractPath())));
  }

  return { serverCrateDir, contractPath, generatedDaemonOpenApiClientSource };
}
