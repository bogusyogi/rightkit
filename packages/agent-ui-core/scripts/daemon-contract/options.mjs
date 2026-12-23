import fs from "node:fs";
import path from "node:path";

const SCHEMA = "rightkit-agent-server.option-gated-routes.v1";

export function canonicalRoutePath(pathValue) {
  return pathValue.replace(/\{([A-Za-z_][A-Za-z0-9_]*)\}/g, ":$1");
}

export function routeKey(method, pathValue) {
  return `${method.toUpperCase()} ${canonicalRoutePath(pathValue)}`;
}

export function serverOptions(optionTablePath) {
  const source = fs.readFileSync(optionTablePath, "utf8");
  const options = new Map();
  for (const match of source.matchAll(
    /server_option\(\s*"([a-z0-9_]+)"\s*,\s*host_options::set_\w+\s*,\s*host_options::\w+\s*,\s*(true|false)\s*,?\s*\)/g,
  )) {
    if (options.has(match[1])) throw new Error(`${optionTablePath}: the option ${match[1]} is set twice`);
    options.set(match[1], match[2] === "true");
  }
  if (options.size === 0) {
    throw new Error(`${optionTablePath}: no server_option("name", set, get, value) entries found; the option table changed shape`);
  }
  return options;
}

export function offOptions(optionTablePath) {
  return [...serverOptions(optionTablePath)].filter(([, value]) => value === false).map(([name]) => name);
}

function fail(file, why) {
  throw new Error(`${file}: ${why}; the contract scripts cannot tell which routes the host's options remove`);
}

function readGatedFile(crateDir) {
  const file = path.join(crateDir, "data", "option-gated-routes.json");
  let doc;
  try {
    doc = JSON.parse(fs.readFileSync(file, "utf8"));
  } catch (error) {
    fail(file, `cannot be read as JSON (${error.message})`);
  }
  if (!doc || typeof doc !== "object" || Array.isArray(doc)) fail(file, "is not a JSON object");
  if (doc.schema !== undefined && doc.schema !== SCHEMA) fail(file, `has the schema ${JSON.stringify(doc.schema)}, expected ${SCHEMA}`);
  let options = doc.options;
  if (options === undefined) {
    options = Object.fromEntries(
      Object.entries(doc).filter(([, value]) => value && typeof value === "object" && !Array.isArray(value) && Array.isArray(value.routes)),
    );
  }
  if (!options || typeof options !== "object" || Array.isArray(options) || Object.keys(options).length === 0) {
    fail(file, "names no options");
  }
  for (const [name, option] of Object.entries(options)) {
    if (!option || typeof option !== "object" || !Array.isArray(option.routes)) fail(file, `the option ${name} has no routes array`);
    if (option.default !== undefined && typeof option.default !== "boolean") fail(file, `the option ${name} has a default that is not a boolean`);
    for (const route of option.routes) {
      if (!route || typeof route.method !== "string" || typeof route.path !== "string" || !route.path.startsWith("/")) {
        fail(file, `the option ${name} has a route without a method and a path`);
      }
      if (route.contract !== undefined && typeof route.contract !== "boolean") fail(file, `the option ${name} has a route whose contract is not a boolean`);
    }
  }
  return { file, options };
}

export function optionRemovedRoutes(crateDir, optionTablePath) {
  const { file, options } = readGatedFile(crateDir);
  const table = serverOptions(optionTablePath);
  const removed = new Set();
  for (const [name, option] of Object.entries(options)) {
    const value = table.has(name) ? table.get(name) : option.default;
    if (typeof value !== "boolean") fail(file, `the option ${name} is neither set in ${optionTablePath} nor given a default`);
    if (value) continue;
    for (const route of option.routes) {
      if (route.contract === true) removed.add(routeKey(route.method, route.path));
    }
  }
  return removed;
}

export function withoutOptionRemovedRoutes(items, keyOf, removed, label) {
  const present = new Set(items.map(keyOf));
  const missing = [...removed].filter((key) => !present.has(key));
  if (missing.length > 0) {
    throw new Error(`${label}: option-gated routes missing from the endpoint tables (the crate's data/option-gated-routes.json and its tables disagree): ${missing.join(", ")}`);
  }
  return items.filter((item) => !removed.has(keyOf(item)));
}
