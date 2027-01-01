import fs from "node:fs";
import path from "node:path";
import { readWithIncludes } from "./openapi-client.mjs";

export const routeKey = (method, routePath) =>
  `${method.toUpperCase()} ${routePath.replace(/\{[A-Za-z_][A-Za-z0-9_]*\}/g, "{}")}`;

function literalEnd(source, i) {
  const c = source[i];
  if (c === "r" || c === "b") {
    const raw = /[A-Za-z0-9_]/.test(source[i - 1] ?? "")
      ? null
      : source.slice(i, i + 260).match(/^b?r(#*)"/);
    if (raw) {
      const end = source.indexOf(`"${raw[1]}`, i + raw[0].length);
      return end < 0 ? source.length : end + raw[1].length + 1;
    }
    return -1;
  }
  if (c === "'") {
    const ch = source
      .slice(i, i + 16)
      .match(/^'(?:\\(?:u\{[0-9A-Fa-f]+\}|x[0-9A-Fa-f]{2}|.)|[^'\\\n])'/);
    return ch ? i + ch[0].length : -1;
  }
  if (c === '"') {
    let k = i + 1;
    while (k < source.length && source[k] !== '"') k += source[k] === "\\" ? 2 : 1;
    return k + 1;
  }
  return -1;
}

function blankComments(source) {
  let out = "";
  let i = 0;
  while (i < source.length) {
    const end = literalEnd(source, i);
    if (end > i) {
      out += source.slice(i, end);
      i = end;
    } else if (source.startsWith("//", i)) {
      const nl = source.indexOf("\n", i);
      const stop = nl < 0 ? source.length : nl;
      out += " ".repeat(stop - i);
      i = stop;
    } else if (source.startsWith("/*", i)) {
      let depth = 0;
      let k = i;
      do {
        if (source.startsWith("/*", k)) {
          depth += 1;
          k += 2;
        } else if (source.startsWith("*/", k)) {
          depth -= 1;
          k += 2;
        } else k += 1;
      } while (depth > 0 && k < source.length);
      out += source.slice(i, k).replace(/[^\n]/g, " ");
      i = k;
    } else {
      out += source[i];
      i += 1;
    }
  }
  return out;
}

function closing(source, start, open, close) {
  let depth = 0;
  for (let i = start; i < source.length; i += 1) {
    const end = literalEnd(source, i);
    if (end > i) {
      i = end - 1;
      continue;
    }
    const c = source[i];
    if (c === open) depth += 1;
    else if (c === close && --depth === 0) return i;
  }
  throw new Error(
    `unbalanced ${open}${close} at offset ${start}: ${source.slice(start, start + 80)}`,
  );
}

const rustFiles = (dir) =>
  fs.readdirSync(dir).flatMap((name) => {
    const full = path.join(dir, name);
    if (fs.statSync(full).isDirectory()) return rustFiles(full);
    return full.endsWith(".rs") ? [full] : [];
  });

const TEST_MOD =
  /#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*([;{])/g;

function testOnlyFiles(files) {
  const declared = new Set();
  for (const file of files) {
    const own = ["mod.rs", "lib.rs", "main.rs"].includes(path.basename(file));
    const base = own
      ? path.dirname(file)
      : path.join(path.dirname(file), path.basename(file, ".rs"));
    for (const m of blankComments(fs.readFileSync(file, "utf8")).matchAll(TEST_MOD)) {
      if (m[2] === ";") {
        declared.add(path.join(base, `${m[1]}.rs`));
        declared.add(path.join(base, m[1]) + path.sep);
      }
    }
  }
  return (file) =>
    declared.has(file) || [...declared].some((d) => d.endsWith(path.sep) && file.startsWith(d));
}

function routesIn(file, root, isTestFile, label) {
  const source = blankComments(fs.readFileSync(file, "utf8"));
  const testBlocks = [...source.matchAll(TEST_MOD)]
    .filter((m) => m[2] === "{")
    .map((m) => {
      const open = m.index + m[0].length - 1;
      try {
        return [open, closing(source, open, "{", "}")];
      } catch (error) {
        throw new Error(`${file}: ${error.message}`);
      }
    });
  const found = [];
  for (const m of source.matchAll(/\.route\(\s*"([^"]+)"\s*,/g)) {
    const open = m.index + ".route".length;
    const args = source.slice(m.index + m[0].length, closing(source, open, "(", ")"));
    const methods = [
      ...new Set(
        [...args.matchAll(/(?:^|[\s.(:])(get|post|put|delete|patch|head|options)\s*\(/g)].map((x) =>
          x[1].toUpperCase(),
        ),
      ),
    ];
    const where = `${label ?? path.relative(root, file)}:${source.slice(0, m.index).split("\n").length}`;
    if (methods.length === 0) throw new Error(`no HTTP method found for route ${m[1]} at ${where}`);
    const test = isTestFile(file) || testBlocks.some(([a, b]) => m.index > a && m.index < b);
    for (const method of methods) found.push({ key: routeKey(method, m[1]), where, test });
  }
  return found;
}

function topLevelKeys(body) {
  const keys = new Map();
  let depth = 0;
  for (let k = 0; k < body.length; k += 1) {
    const c = body[k];
    if (c === '"') {
      const end = literalEnd(body, k);
      if (depth === 1 && /^\s*:/.test(body.slice(end)))
        keys.set(body.slice(k + 1, end - 1), end + body.slice(end).indexOf(":") + 1);
      k = end - 1;
      continue;
    }
    if ("{[".includes(c)) depth += 1;
    else if ("}]".includes(c)) depth -= 1;
  }
  return keys;
}

function requestSchemas(files) {
  const schemas = {};
  for (const file of files) {
    const source = blankComments(fs.readFileSync(file, "utf8"));
    for (const m of source.matchAll(
      /"([A-Z][A-Za-z0-9]+)"(?:\.to_string\(\)|\.into\(\)|\.to_owned\(\))?\s*,\s*json!\(\s*\{/g,
    )) {
      if (schemas[m[1]]) continue;
      const open = m.index + m[0].length - 1;
      const body = source.slice(open, closing(source, open, "{", "}") + 1);
      const keys = topLevelKeys(body);
      const valueAt = (name) => body.slice(keys.get(name)).trimStart();
      const required = keys.has("required")
        ? [...(valueAt("required").match(/^\[([^\]]*)\]/)?.[1] ?? "").matchAll(/"([^"]+)"/g)].map(
            (x) => x[1],
          )
        : [];
      let properties = null;
      if (
        keys.has("properties") &&
        valueAt("properties").startsWith("{") &&
        /^false\b/.test(keys.has("additionalProperties") ? valueAt("additionalProperties") : "")
      ) {
        const start = keys.get("properties") + body.slice(keys.get("properties")).indexOf("{");
        properties = [
          ...topLevelKeys(body.slice(start, closing(body, start, "{", "}") + 1)).keys(),
        ].sort();
      }
      schemas[m[1]] = { required, closedProperties: properties };
    }
  }
  return Object.fromEntries(Object.entries(schemas).sort(([a], [b]) => a.localeCompare(b)));
}

/**
 * `sourceOf` is for a host that holds the server crates in folders of its own, under package names
 * of its own: given a crate's folder name it returns `{ dir, version }`, and `version` is then the
 * server crate's own. Every location is written as `<name>-<version>/<file>`, as it is for a
 * registry copy. Without it the lock at `lockPath` names the versions.
 */
export function readServedRoutes({ crate, lockPath, lockName = "Cargo.lock", sourceOf, version }) {
  if (sourceOf && !version) throw new Error("readServedRoutes: sourceOf needs the server crate's version");
  const registry = path.dirname(crate);
  const engineLock = sourceOf ? "" : fs.readFileSync(lockPath, "utf8");
  const labels = new Map();
  const label = (root, dir, sources) => {
    for (const file of sources) labels.set(file, path.join(root, path.relative(dir, file)));
  };
  const lockVersion = (name) => {
    const m = engineLock.match(new RegExp(`name = "${name}"\\r?\\nversion = "([^"]+)"`));
    if (!m) throw new Error(`${lockName} has no ${name}`);
    return m[1];
  };
  const own = rustFiles(path.join(crate, "src"));
  if (sourceOf) label(`${path.basename(crate)}-${version}`, crate, own);
  const merged = new Set();
  for (const file of own)
    for (const m of fs.readFileSync(file, "utf8").matchAll(/\.merge\(\s*([a-z_][a-z0-9_]*)::/g))
      if (!["crate", "self", "super"].includes(m[1])) merged.add(m[1].replace(/_/g, "-"));
  // Local workspace crates are unversioned siblings. Registry sources must match the lock.
  const workspace = path.basename(crate) === "rightkit-agent-server";
  const mergedCrates = [];
  const files = [...own];
  const schemaFiles = [...own];
  for (const name of [...merged].sort()) {
    const held = sourceOf?.(name);
    const locked = `${name}-${held ? held.version : lockVersion(name)}`;
    mergedCrates.push(locked);
    const sources = rustFiles(held ? path.join(held.dir, "src") : path.join(registry, workspace ? name : locked, "src"));
    if (held) label(locked, held.dir, sources);
    files.push(...sources);
    // Request schemas move with their handlers. External routers keep their own schema catalog.
    if (name.startsWith("rightkit-agent-server-")) schemaFiles.push(...sources);
  }
  const isTestFile = testOnlyFiles(files);
  const all = files.flatMap((file) => routesIn(file, registry, isTestFile, labels.get(file)));
  const contract = readWithIncludes(path.join(crate, "src", "api_contract.rs"));
  const published = [
    ...contract.matchAll(/ApiEndpoint\s*\{\s*method:\s*"([^"]+)",\s*path:\s*"([^"]+)",/g),
    ...contract.matchAll(/endpoint!\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,/g),
  ].map((m) => routeKey(m[1], m[2]));
  const gated = JSON.parse(
    fs.readFileSync(path.join(crate, "data", "option-gated-routes.json"), "utf8"),
  ).options;
  const unlisted = Object.entries(gated).flatMap(([option, o]) =>
    o.routes.filter((r) => !r.contract).map((r) => ({ key: routeKey(r.method, r.path), option })),
  );
  const servedKeys = new Set(all.filter((r) => !r.test).map((r) => r.key));
  const byKey = (rows) =>
    [...new Map(rows.map((r) => [r.key, r])).values()].sort((a, b) => a.key.localeCompare(b.key));
  return {
    crate: sourceOf ? `${path.basename(crate)}-${version}` : path.basename(crate),
    requestSchemas: requestSchemas(schemaFiles),
    mergedCrates,
    served: byKey(all.filter((r) => !r.test)).map(({ key, where }) => ({ key, where })),
    testOnly: byKey(all.filter((r) => r.test && !servedKeys.has(r.key))).map(({ key, where }) => ({
      key,
      where,
    })),
    optionGatedUnlisted: byKey(unlisted),
    published: [...new Set(published)].sort(),
  };
}
