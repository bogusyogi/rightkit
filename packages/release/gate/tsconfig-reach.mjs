// The reach of a tsconfig chain and the files a type check opens beyond what it names: what `right-release typecheck` and
// app-sync read to place a frontend's paths. Kept from the retired read-set synthesis (gate v0.6 S31, #2382).
import fs from "node:fs";
import path from "node:path";

const posix = (p) => String(p).split(path.sep).join("/");
const under = (file, dir) => dir === "." || file === dir || file.startsWith(`${dir}/`);

export function parseJsonc(text) {
  const src = String(text).replace(/^﻿/, "");
  let out = "";
  for (let i = 0; i < src.length;) {
    const c = src[i];
    if (c === '"') {
      const start = i;
      i += 1;
      while (i < src.length && src[i] !== '"') i += src[i] === "\\" ? 2 : 1;
      i += 1;
      out += src.slice(start, i);
    } else if (c === "/" && src[i + 1] === "/") {
      while (i < src.length && src[i] !== "\n") i += 1;
    } else if (c === "/" && src[i + 1] === "*") {
      const end = src.indexOf("*/", i + 2);
      i = end < 0 ? src.length : end + 2;
    } else if (c === ",") {
      let j = i + 1;
      for (;;) {
        while (j < src.length && /\s/.test(src[j])) j += 1;
        if (src[j] === "/" && src[j + 1] === "/") { while (j < src.length && src[j] !== "\n") j += 1; }
        else if (src[j] === "/" && src[j + 1] === "*") { const end = src.indexOf("*/", j + 2); j = end < 0 ? src.length : end + 2; }
        else break;
      }
      if (src[j] !== "}" && src[j] !== "]") out += c;
      i += 1;
    } else { out += c; i += 1; }
  }
  return JSON.parse(out);
}

const strings = (v) => (Array.isArray(v) ? v.filter((x) => typeof x === "string") : typeof v === "string" ? [v] : []);

// Every path a package's tsconfig.json, and each file it extends, can make the compiler look at: the configuration
// files themselves and the fixed start of each pattern. Paths are from the repository's root. `ok: false` when a
// file of the chain cannot be read as a tsconfig or a path cannot be placed, and the caller then reads `.`.
export function tsconfigReach(root, dir, { read = (f) => fs.readFileSync(path.join(root, f), "utf8"), exists = (f) => fs.existsSync(path.join(root, f)) } = {}) {
  const configs = [];
  const paths = [];
  const todo = [path.posix.join(dir, "tsconfig.json")];
  while (todo.length) {
    const file = path.posix.normalize(todo.pop());
    if (configs.includes(file)) continue;
    if (file.startsWith("../") || path.posix.isAbsolute(file)) return { ok: false, why: `${file} is outside the repository` };
    configs.push(file);
    let config;
    try { config = parseJsonc(read(file)); } catch (e) { return { ok: false, why: `${file}: ${e.message}` }; }
    if (!config || typeof config !== "object" || Array.isArray(config)) return { ok: false, why: `${file} is not an object` };
    const here = path.posix.dirname(file);
    const place = (p) => {
      if (p.includes("${")) return null; // a template variable: where it points is not in this file
      const fixed = p.split(/[*?]/)[0];
      const resolved = path.posix.normalize(path.posix.isAbsolute(fixed) ? fixed : path.posix.join(here, fixed));
      return path.posix.isAbsolute(resolved) || resolved.startsWith("../") || resolved === ".." ? null : resolved.replace(/\/$/, "") || ".";
    };
    for (const ext of strings(config.extends)) {
      if (!ext.startsWith(".") && !path.posix.isAbsolute(ext)) continue; // a package's tsconfig: installed, so in the setup's key
      const target = place(ext);
      if (target === null) return { ok: false, why: `${file} extends ${ext}` };
      const named = [target, `${target}.json`, `${target}/tsconfig.json`].find((f) => f.endsWith(".json") && exists(f));
      if (!named) return { ok: false, why: `${file} extends ${ext}, which is not a file here` };
      todo.push(named);
    }
    const options = config.compilerOptions && typeof config.compilerOptions === "object" ? config.compilerOptions : {};
    const listed = [
      ...strings(config.include), ...strings(config.files),
      ...(Array.isArray(config.references) ? config.references.flatMap((r) => strings(r?.path)) : []),
      ...strings(options.rootDirs), ...strings(options.typeRoots), ...strings(options.baseUrl), ...strings(options.rootDir),
    ];
    const base = typeof options.baseUrl === "string" ? options.baseUrl : ".";
    for (const targets of Object.values(options.paths && typeof options.paths === "object" ? options.paths : {})) {
      for (const t of strings(targets)) listed.push(path.posix.isAbsolute(t) ? t : path.posix.join(base, t));
    }
    for (const p of listed) {
      const placed = place(p);
      if (placed === null) return { ok: false, why: `${file} names ${p}, which is not a place in this repository` };
      paths.push(placed);
    }
  }
  return { ok: true, configs: configs.sort(), paths: [...new Set(paths)].sort() };
}

// ---- tsc:<package> ----

const installed = (f) => f.split("/").includes("node_modules");

// What `tsc:<package>` reads: the package's folder, the folders of the workspace packages it declares (and theirs,
// which the planner put in the row), and its install's files. `["."]` when that cannot be shown: the package is the
// repository's root, no lockfile is above it, or its tsconfig reaches a place outside those folders.

// The files of `listed` (absolute, as `tsc --listFilesOnly` prints them) that are in the repository, are not
// installed, and are not under what the check says it reads. Links are followed first: a workspace package reached
// through node_modules is the folder it links to.
export function outsideReads(listed, reads, root, { realpath = (f) => fs.realpathSync(f) } = {}) {
  // A listed file may have disappeared. Resolve its nearest existing parent so
  // an alias of the repository (including /var on macOS) cannot hide that read.
  const real = (f) => {
    let dir = path.resolve(f);
    const tail = [];
    for (;;) {
      try { return path.join(realpath(dir), ...tail); } catch {
        const parent = path.dirname(dir);
        if (parent === dir) return path.resolve(f);
        tail.unshift(path.basename(dir));
        dir = parent;
      }
    }
  };
  const base = real(root);
  const out = new Set();
  for (const file of listed) {
    if (!file) continue;
    const rel = path.relative(base, real(path.resolve(root, file)));
    if (!rel || rel.startsWith("..") || path.isAbsolute(rel)) continue; // outside the repository: the machine's own
    const name = posix(rel);
    if (installed(name) || reads.some((r) => under(name, r))) continue;
    out.add(name);
  }
  return [...out].sort();
}
