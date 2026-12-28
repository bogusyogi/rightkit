// What an npm package.json promises to a consumer, and how to run npm (scripts/ci/live-consumer.mjs).
import fs from "node:fs";
import path from "node:path";

/** How to run npm without a shell: node + npm-cli.js beside the running node, else the npm shim. */
export function npmCliCommand({ execPath = process.execPath, platform = process.platform, exists = fs.existsSync } = {}) {
  const candidates = [
    path.join(path.dirname(execPath), "node_modules", "npm", "bin", "npm-cli.js"),
    path.join(path.dirname(execPath), "..", "lib", "node_modules", "npm", "bin", "npm-cli.js"),
  ];
  const cli = candidates.find((c) => exists(c));
  if (cli) return { command: execPath, prefix: [cli], shell: false };
  return { command: platform === "win32" ? "npm.cmd" : "npm", prefix: [], shell: platform === "win32" };
}

/**
 * What a package.json promises. Returns { subpaths: [{ subpath, spec, runtime: [files], types: [files], testConditions }],
 * patterns: [subpath], files: [every non-pattern file the manifest points at], bins, binMap: { binName: file }, hasEntry }.
 */
export function declaredEntries(pkg) {
  const rel = (v) => (typeof v === "string" && v.startsWith("./") ? v.slice(2) : typeof v === "string" && v && !v.startsWith("/") ? v : "");
  const files = new Set(); const bins = []; const binMap = {};
  const addFile = (v) => { const r = rel(v); if (r && !r.includes("*")) files.add(r); };
  for (const key of ["main", "module", "types", "typings"]) addFile(pkg[key]);
  if (typeof pkg.bin === "string") { addFile(pkg.bin); bins.push(rel(pkg.bin)); binMap[String(pkg.name ?? "").replace(/^@[^/]+\//, "")] = rel(pkg.bin); }
  else if (pkg.bin && typeof pkg.bin === "object") for (const [name, v] of Object.entries(pkg.bin)) { addFile(v); bins.push(rel(v)); binMap[name] = rel(v); }

  const collect = (node, underTypes, out, conditions = []) => {
    if (typeof node === "string") {
      const r = rel(node);
      if (r) {
        (underTypes ? out.types : out.runtime).push(r);
        if (!underTypes) out.runtimeConditions.push(conditions);
      }
    }
    else if (Array.isArray(node)) node.forEach((n) => collect(n, underTypes, out, conditions));
    else if (node && typeof node === "object") for (const [k, v] of Object.entries(node)) collect(v, underTypes || k === "types", out, [...conditions, k]);
  };
  const subpaths = []; const patterns = [];
  const exp = pkg.exports;
  if (exp !== undefined && exp !== null) {
    const map = typeof exp === "object" && !Array.isArray(exp) && Object.keys(exp).some((k) => k.startsWith(".")) ? exp : { ".": exp };
    for (const [subpath, target] of Object.entries(map)) {
      if (subpath.includes("*")) { patterns.push(subpath); continue; }
      const out = { runtime: [], types: [], runtimeConditions: [] };
      collect(target, false, out);
      for (const f of [...out.runtime, ...out.types]) if (!f.includes("*")) files.add(f);
      const testConditions = [...new Set(out.runtimeConditions.flat().filter((c) => c === "development" || c === "test"))];
      // Test-only subpaths retain their production-denial requirement even if a default branch leaks.
      const testOnly = /^\.\/testing(?:\/|$)/.test(subpath) || (out.runtimeConditions.length > 0 && out.runtimeConditions.every((cs) => cs.some((c) => c === "development" || c === "test")));
      subpaths.push({ subpath, spec: subpath === "." ? pkg.name : `${pkg.name}/${subpath.slice(2)}`, runtime: out.runtime, types: out.types, testConditions: testOnly ? testConditions : null });
    }
  } else if (pkg.main) subpaths.push({ subpath: ".", spec: pkg.name, runtime: [rel(pkg.main)], types: [] });
  return { subpaths, patterns, files: [...files], bins, binMap, hasEntry: subpaths.length > 0 || files.size > 0 };
}
/** `rightkit.publishCheck.skipImport`: subpaths a package declares cannot be imported in plain Node (DOM or Tauri host only). */
export function skipImportList(pkg, declared) {
  const raw = pkg?.rightkit?.publishCheck?.skipImport;
  if (raw === undefined) return { list: [], problems: [] };
  if (!Array.isArray(raw) || raw.some((v) => typeof v !== "string")) return { list: [], problems: [`${pkg.name}: rightkit.publishCheck.skipImport must be an array of exports subpaths`] };
  const known = new Set(declared.subpaths.map((s) => s.subpath));
  const stray = raw.filter((v) => !known.has(v));
  return { list: raw, problems: stray.length ? [`${pkg.name}: rightkit.publishCheck.skipImport names ${stray.join(", ")}, which package.json does not export`] : [] };
}
