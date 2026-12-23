#!/usr/bin/env node
// Mint an update-access license through the RightApps admin API. Development tool: not in the published files.
//
// Usage:
//   node scripts/mint-license.mjs --product <app-key> --server <origin> --tiers <json> --tier <name> --email a@b.com
//   node scripts/mint-license.mjs ... --updates-days 730
//   node scripts/mint-license.mjs ... --key ABCD-EF12-3456        (use a specific key)
//   node scripts/mint-license.mjs ... --dry-run                   (print the payload, do not write)
//
// Required:
//   --product   Right Suite app key, lowercase letters, digits and dashes (for example "example-app").
//   --server    API origin, https (http only for a loopback host), for example "https://api.example.test".
//   --tiers     JSON object of tier name -> { "seats": positive integer, "sku": "UPPER-CASE-SKU" }.
// Optional:
//   --tier      Tier to mint. Default: the first tier in --tiers.
//   --store     Store slug sent in the x-store-slug header. Default "rightapps".
//   --updates-days N | --updates-until YYYY-MM-DD   Cap the update window. Omit for lifetime update access.
//
// The admin credential is read from the RIGHTAPPS_ADMIN_TOKEN environment variable. It is never printed.

const APP_KEY = /^[a-z][a-z0-9-]*$/u;
const SKU = /^[A-Z][A-Z0-9-]*$/u;
const STORE_SLUG = /^[a-z0-9][a-z0-9-]*$/u;
const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

function fail(message) {
  console.error(`[mint-license] ${message}`);
  process.exit(1);
}

function arg(name, fallback = undefined) {
  const i = process.argv.indexOf(`--${name}`);
  if (i === -1) return fallback;
  const v = process.argv[i + 1];
  return v && !v.startsWith("--") ? v : true;
}

function parsePositiveInt(value, name) {
  const number = Number.parseInt(value, 10);
  if (!Number.isFinite(number) || number <= 0) fail(`${name} must be a positive integer`);
  return number;
}

function parseProduct(value) {
  if (typeof value !== "string" || !APP_KEY.test(value)) fail("--product must be a Right Suite app key");
  return value;
}

function parseServer(value) {
  if (typeof value !== "string") fail("--server is required");
  let url;
  try {
    url = new URL(value);
  } catch {
    fail("--server must be an absolute URL");
  }
  const loopbackHttp = url.protocol === "http:" && LOOPBACK_HOSTS.has(url.hostname);
  if (url.protocol !== "https:" && !loopbackHttp) fail("--server must be https (http only for a loopback host)");
  if (url.pathname !== "/" || url.search || url.hash) fail("--server must be an origin with no path");
  return url.origin;
}

function parseTiers(value) {
  if (typeof value !== "string") fail("--tiers is required, as a JSON object");
  let parsed;
  try {
    parsed = JSON.parse(value);
  } catch {
    fail("--tiers is not valid JSON");
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) fail("--tiers must be a JSON object");
  const tiers = new Map();
  for (const [name, spec] of Object.entries(parsed)) {
    if (!/^[a-z][a-z0-9-]*$/u.test(name)) fail(`tier name "${name}" must be lowercase letters, digits and dashes`);
    if (typeof spec !== "object" || spec === null) fail(`tier "${name}" must be an object`);
    if (!Number.isInteger(spec.seats) || spec.seats <= 0) fail(`tier "${name}" needs a positive integer seats`);
    if (typeof spec.sku !== "string" || !SKU.test(spec.sku)) fail(`tier "${name}" needs an upper-case sku`);
    tiers.set(name, { seats: spec.seats, sku: spec.sku });
  }
  if (tiers.size === 0) fail("--tiers names no tier");
  return tiers;
}

const product = parseProduct(arg("product"));
const server = parseServer(arg("server"));
const tiers = parseTiers(arg("tiers"));
const storeArg = arg("store", "rightapps");
if (typeof storeArg !== "string" || !STORE_SLUG.test(storeArg)) fail("--store must be a store slug");
const tier = String(arg("tier", [...tiers.keys()][0])).toLowerCase();
if (!tiers.has(tier)) fail(`unknown tier "${tier}"; use one of: ${[...tiers.keys()].join(" | ")}`);
const dryRun = arg("dry-run", false) === true;
const email = typeof arg("email") === "string" ? arg("email") : undefined;
const licenseKey = typeof arg("key") === "string" ? String(arg("key")).toUpperCase() : undefined;
const updatesDaysArg = arg("updates-days");
const updatesUntilArg = arg("updates-until");

let updatesDurationDays = null;
if (typeof updatesDaysArg === "string") {
  updatesDurationDays = parsePositiveInt(updatesDaysArg, "--updates-days");
} else if (typeof updatesUntilArg === "string") {
  const target = new Date(updatesUntilArg);
  if (Number.isNaN(target.getTime())) fail(`invalid --updates-until date: ${updatesUntilArg}`);
  updatesDurationDays = Math.ceil((target.getTime() - Date.now()) / 86_400_000);
  if (updatesDurationDays <= 0) fail("--updates-until must be in the future");
}

const chosen = tiers.get(tier);
const payload = {
  appKey: product,
  seats: chosen.seats,
  ...(email ? { email } : {}),
  ...(licenseKey ? { licenseKey } : {}),
  ...(updatesDurationDays ? { updatesDurationDays } : {}),
};

console.log("-".repeat(60));
console.log(`App         : ${product}`);
console.log(`Server      : ${server}`);
console.log(`Tier        : ${tier} (${chosen.seats} devices)`);
console.log(`SKU         : ${chosen.sku}`);
console.log(`Updates     : ${updatesDurationDays ? `${updatesDurationDays} days` : "LIFETIME"}`);
console.log(`Email       : ${email ?? "(none)"}`);
console.log(`License key : ${licenseKey ?? "(generated by RightApps)"}`);
console.log("-".repeat(60));

if (dryRun) {
  console.log("[dry-run] API write skipped. Payload:");
  console.log(JSON.stringify(payload, null, 2));
  process.exit(0);
}

const token = process.env.RIGHTAPPS_ADMIN_TOKEN;
if (!token) fail("RIGHTAPPS_ADMIN_TOKEN is required");

const response = await fetch(`${server}/v1/admin/licenses`, {
  method: "POST",
  headers: {
    authorization: `Bearer ${token}`,
    "content-type": "application/json",
    "x-store-slug": storeArg,
  },
  body: JSON.stringify(payload),
});

const text = await response.text();
let body;
try {
  body = JSON.parse(text);
} catch {
  body = text;
}

if (!response.ok) {
  fail(
    `RightApps license mint failed: ${response.status} ${typeof body === "string" ? body : JSON.stringify(body)}`,
  );
}

console.log(`\nMinted ${body.licenseKey} - give this key to the buyer.`);
console.log(JSON.stringify(body, null, 2));
