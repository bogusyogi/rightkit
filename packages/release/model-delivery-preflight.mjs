#!/usr/bin/env node
// Read-only release proof for model downloads: the pinned R2 objects exist at their size, and the model Worker refuses
// anonymous traffic and serves a granted download. Every account, bucket, key, route and pin comes from the release
// config section `modelDelivery`. Credentials are read from the environment and never printed.
import { realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";

const R2_TIMEOUT_MS = 30_000;
const WORKER_TIMEOUT_MS = 20_000;
const TOKEN_ENV = "CLOUDFLARE_API_TOKEN";

export class ModelPreflightError extends Error {
  constructor(message, exitCode = 1) { super(message); this.name = "ModelPreflightError"; this.exitCode = exitCode; }
}
const refuse = (message, exitCode) => { throw new ModelPreflightError(message, exitCode); };
const text = (value, label) => (typeof value === "string" && value.trim() ? value : refuse(`modelDelivery.${label} must be a non-empty string`, 2));
const size = (value, label) => (Number.isSafeInteger(value) && value > 0 ? value : refuse(`modelDelivery.${label} must be a positive integer`, 2));
const list = (value, label) => (Array.isArray(value) && value.length ? value : refuse(`modelDelivery.${label} must be a non-empty array`, 2));

export async function preflightModelObjects(r2, { env = process.env, fetchImpl = fetch, log = console.log } = {}) {
  if (!r2) refuse("the release config has no modelDelivery.r2 section", 2);
  const account = text(r2.accountId, "r2.accountId");
  const bucket = text(r2.bucket, "r2.bucket");
  const expected = list(r2.objects, "r2.objects").map((object, index) => ({
    key: text(object?.key, `r2.objects[${index}].key`),
    sizeBytes: size(object?.sizeBytes, `r2.objects[${index}].sizeBytes`),
  }));
  const token = env[TOKEN_ENV];
  if (!token) {
    refuse(`${TOKEN_ENV} is not set. Set a token with Workers R2 Storage: Edit scope.\nIf you cannot provide a token, the local R2 size assertion cannot run.`, 2);
  }

  const found = new Map();
  for (const prefix of new Set(expected.map(({ key }) => key.slice(0, key.lastIndexOf("/") + 1)))) {
    let cursor = "";
    do {
      const url = new URL(`https://api.cloudflare.com/client/v4/accounts/${account}/r2/buckets/${bucket}/objects`);
      url.searchParams.set("prefix", prefix);
      if (cursor) url.searchParams.set("cursor", cursor);
      const response = await fetchImpl(url, { headers: { authorization: `Bearer ${token}` }, signal: AbortSignal.timeout(R2_TIMEOUT_MS) });
      const body = await response.json().catch(() => ({}));
      if (!response.ok || !body.success) refuse(`R2 list failed for ${prefix}: ${response.status} ${JSON.stringify(body.errors ?? null)}`);
      const page = Array.isArray(body.result) ? body.result : body.result?.objects ?? [];
      for (const object of page) {
        const key = object.key || object.name;
        if (key) found.set(key, object);
      }
      cursor = body.result_info?.cursor || body.result?.cursor || "";
    } while (cursor);
  }

  for (const { key, sizeBytes } of expected) {
    const object = found.get(key);
    if (!object) refuse(`Missing R2 object: ${key}`);
    if (object.size !== sizeBytes) refuse(`R2 object size mismatch for ${key}: ${object.size} != ${sizeBytes}`);
    log(`ok ${key} size=${object.size}`);
  }
  log("model R2 preflight passed.");
}

export async function preflightModelWorker(worker, { env = process.env, fetchImpl = fetch, log = console.log } = {}) {
  if (!worker) refuse("the release config has no modelDelivery.worker section", 2);
  const override = worker.baseUrlEnv ? env[worker.baseUrlEnv] : "";
  const base = text(override || worker.baseUrl, "worker.baseUrl").replace(/\/+$/, "");
  const userAgent = text(worker.userAgent, "worker.userAgent");
  const routes = list(worker.routes, "worker.routes");
  const grant = worker.grant;
  const granted = text(grant?.route, "worker.grant.route");
  const grantedSize = size(grant?.sizeBytes, "worker.grant.sizeBytes");
  const grantPath = text(grant?.path, "worker.grant.path");
  const request = (route, { headers = {}, ...options } = {}) => fetchImpl(`${base}/${route.replace(/^\/+/, "")}`, {
    ...options,
    headers: { "user-agent": userAgent, "accept-encoding": "identity", ...headers },
    signal: AbortSignal.timeout(WORKER_TIMEOUT_MS),
  });

  for (const route of routes) {
    const statuses = list(route?.status, "worker.routes[].status");
    const routePath = text(route.path, "worker.routes[].path");
    const response = await request(routePath, { method: "HEAD" });
    if (!statuses.includes(response.status)) refuse(`${routePath} returned ${response.status}, expected one of ${statuses.join(", ")}`);
    if (route.wwwAuthenticate) {
      // The refusal status is the gate; a realm is checked only when the Worker sends one.
      const sent = response.headers.get("www-authenticate") ?? "";
      if (sent && sent !== route.wwwAuthenticate) refuse(`${routePath} WWW-Authenticate=${JSON.stringify(sent)}, expected ${JSON.stringify(route.wwwAuthenticate)}`);
    }
    log(`ok ${routePath} status=${response.status}`);
  }

  // The app's own download path: a scoped grant, then a one-byte ranged GET that must report the pinned size.
  const grantResponse = await request(grantPath, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(grant.body) });
  if (!grantResponse.ok) refuse(`model grant for ${granted} returned ${grantResponse.status}: ${JSON.stringify((await grantResponse.text()).slice(0, 200))}`);
  const token = (await grantResponse.json()).token;
  if (!token) refuse(`model grant for ${granted} returned no token`);
  const ranged = await request(granted, { headers: { authorization: `Bearer ${token}`, range: "bytes=0-0" } });
  const contentRange = ranged.headers.get("content-range") ?? "";
  await ranged.body?.cancel();
  if (!ranged.ok) refuse(`${granted} granted GET returned ${ranged.status}`);
  if (ranged.status !== 206 || !contentRange.endsWith(`/${grantedSize}`)) {
    refuse(`${granted} granted GET: status=${ranged.status} Content-Range=${JSON.stringify(contentRange)}, expected 206 .../${grantedSize}`);
  }
  log(`ok granted ${granted} status=${ranged.status} ${contentRange}`);
  log("model Worker preflight passed.");

  const bearer = worker.bearerEnv ? env[worker.bearerEnv] : "";
  if (!bearer) {
    log(`authenticated model Worker preflight skipped (${worker.bearerEnv ?? "no bearerEnv"} not set).`);
    return;
  }
  for (const route of list(worker.authenticated, "worker.authenticated")) {
    const routePath = text(route?.path, "worker.authenticated[].path");
    const expectedLength = size(route.sizeBytes, "worker.authenticated[].sizeBytes");
    const response = await request(routePath, { method: "HEAD", headers: { authorization: `Bearer ${bearer}` } });
    if (response.status !== 200) refuse(`${routePath} authenticated HEAD returned ${response.status}, expected 200`);
    const length = Number(response.headers.get("content-length") ?? -1);
    if (length !== expectedLength) refuse(`${routePath} authenticated Content-Length=${length}, expected ${expectedLength}`);
    log(`ok authenticated ${routePath} status=${response.status} content-length=${length}`);
  }
  log("authenticated model Worker preflight passed.");
}

const CHECKS = { r2: preflightModelObjects, worker: preflightModelWorker };

async function main(argv) {
  const [name, ...rest] = argv;
  if (!Object.hasOwn(CHECKS, name ?? "") || (rest.length && (rest.length !== 2 || rest[0] !== "--config"))) {
    refuse("usage: right-release model preflight <r2|worker> [--config <file>]", 2);
  }
  const file = path.resolve(rest[1] ?? defaultReleaseConfigFile());
  const config = await importReleaseConfig(file);
  await CHECKS[name](config?.modelDelivery?.[name]);
}

const realOrSelf = (file) => { try { return realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(error.message);
    process.exit(error.exitCode ?? 1);
  });
}
