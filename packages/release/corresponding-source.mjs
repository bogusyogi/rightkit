#!/usr/bin/env node
// Deterministic corresponding-source archives for binary-runtime components under a reciprocal licence (an LGPL
// FFmpeg, and any other shipped binary). Ported from an app's Python generator; the tar bytes are laid out as that
// generator's (Python tarfile, USTAR). Never touches the network: every input is a path inside the repository.
//
//   right-release corresponding-source --manifest <rows.json> [--out runtime-source] [--repo-root .] [--component <name>]
//
// The manifest is {"rows": [...]}; every row carries all of REQUIRED_ROW_FIELDS. Each row writes
// <out>/<component>/<version>/<component>-<version>-<target>.tar.zst (.tar when this Node has no zstd) and the
// matching .manifest.json.
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import zlib from "node:zlib";
import { invokedDirectly } from "./invoked-directly.mjs";

export const REQUIRED_ROW_FIELDS = Object.freeze([
  "component", "version", "target", "source_root", "source_revision",
  "configure_args", "patches", "source_sha256", "binary_sha256", "notice_path",
]);
// A provenance label in the manifest, not an importable package subpath.
const GENERATOR = ["@rightkit/release", "corresponding-source.mjs"].join("/");
const ZSTD_LEVEL = 3;
const BLOCK = 512;
const RECORD = BLOCK * 20;

/** A binary-runtime row, or its source snapshot, violates the contract. */
export class RowError extends Error {}

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

// The real path of `target` under `base`; for a path that does not exist, the real path of its deepest existing parent
// plus the rest, so a link cannot hide an escape.
function realResolve(base, target) {
  const full = path.resolve(base, target);
  try { return realpathSync(full); }
  catch {
    const parent = path.dirname(full);
    return parent === full ? full : path.join(realResolve(parent, "."), path.basename(full));
  }
}

const statOrNull = (file) => { try { return statSync(file); } catch { return null; } };

function requireString(name, field, value) {
  if (typeof value !== "string") throw new RowError(`${name}: ${field} must be a string`);
}

/** Reject a binary-runtime row missing any contract field. */
export function validateRow(row, repoRoot) {
  if (row === null || typeof row !== "object" || Array.isArray(row)) throw new RowError("row is not a JSON object");
  const name = row.component ?? "<unnamed row>";
  for (const field of REQUIRED_ROW_FIELDS) {
    if (!Object.hasOwn(row, field) || row[field] === null) throw new RowError(`${name}: missing required field '${field}'`);
    if (typeof row[field] === "string" && !row[field].trim()) throw new RowError(`${name}: required field '${field}' is empty`);
  }
  if (!Array.isArray(row.configure_args)) throw new RowError(`${name}: configure_args must be a list`);
  if (!Array.isArray(row.patches)) throw new RowError(`${name}: patches must be a list`);
  for (const field of ["source_sha256", "binary_sha256"]) {
    if (typeof row[field] !== "string" || !/^[0-9a-f]{64}$/.test(row[field])) throw new RowError(`${name}: ${field} must be 64 lowercase hex chars`);
  }
  for (const field of ["component", "version", "source_root", "notice_path"]) requireString(name, field, row[field]);
  const root = realResolve(repoRoot, ".");
  const sourceRoot = realResolve(root, row.source_root);
  const inside = path.relative(root, sourceRoot);
  if (inside === ".." || inside.startsWith(`..${path.sep}`) || path.isAbsolute(inside)) throw new RowError(`${name}: source_root escapes the repository`);
  if (!statOrNull(sourceRoot)?.isDirectory()) throw new RowError(`${name}: source_root does not exist: ${row.source_root}`);
  if (!statOrNull(path.resolve(root, row.notice_path))?.isFile()) throw new RowError(`${name}: notice_path does not exist: ${row.notice_path}`);
  for (const patch of row.patches) {
    requireString(name, "patches entry", patch);
    if (!statOrNull(path.resolve(root, patch))?.isFile()) throw new RowError(`${name}: patch does not exist: ${patch}`);
  }
}

function writeOctal(header, offset, length, value) {
  const digits = value.toString(8);
  if (digits.length > length - 1) throw new RowError("tar number field overflow");
  header.write(`${digits.padStart(length - 1, "0")}\0`, offset, "ascii");
}

// The USTAR split of a name over 100 bytes into prefix (155) and name (100) at a slash.
function splitName(name) {
  if (Buffer.byteLength(name) <= 100) return { name, prefix: "" };
  const parts = name.split("/");
  for (let i = 1; i < parts.length; i += 1) {
    const prefix = parts.slice(0, i).join("/");
    const rest = parts.slice(i).join("/");
    if (Buffer.byteLength(prefix) <= 155 && Buffer.byteLength(rest) <= 100) return { name: rest, prefix };
  }
  throw new RowError(`name is too long for a USTAR archive: ${name}`);
}

function ustarHeader(entryName, { mode, size, type }) {
  const header = Buffer.alloc(BLOCK);
  const { name, prefix } = splitName(entryName);
  header.write(name, 0, 100, "utf8");
  writeOctal(header, 100, 8, mode);
  writeOctal(header, 108, 8, 0); // uid
  writeOctal(header, 116, 8, 0); // gid
  writeOctal(header, 124, 12, size);
  writeOctal(header, 136, 12, 0); // mtime
  header.fill(" ", 148, 156);
  header.write(type, 156, "ascii");
  header.write("ustar\u000000", 257, "ascii");
  header.write(prefix, 345, 155, "utf8");
  const checksum = header.reduce((sum, byte) => sum + byte, 0);
  header.write(`${checksum.toString(8).padStart(6, "0")}\0`, 148, "ascii");
  return header;
}

/** Tar the pinned local snapshot with sorted entries and fixed metadata. Links and special files are refused. */
export function buildDeterministicTar(sourceRoot) {
  const root = realpathSync(sourceRoot);
  const entries = [];
  const walk = (dir, prefix) => {
    for (const child of readdirSync(dir)) {
      const full = path.join(dir, child);
      const rel = prefix + child;
      const stat = lstatSync(full, { bigint: true });
      entries.push({ rel, full, stat });
      if (stat.isDirectory()) walk(full, `${rel}/`);
    }
  };
  walk(root, "");
  // UTF-8 byte order is code point order, the same on every host and locale.
  entries.sort((a, b) => Buffer.compare(Buffer.from(a.rel), Buffer.from(b.rel)));
  const chunks = [];
  const linked = new Set();
  for (const { rel, full, stat } of entries) {
    if (stat.isDirectory()) {
      chunks.push(ustarHeader(`${rel}/`, { mode: 0o755, size: 0, type: "5" }));
      continue;
    }
    const inode = `${stat.dev}:${stat.ino}`;
    if (!stat.isFile() || (stat.nlink > 1n && linked.has(inode))) throw new RowError(`unsupported entry type in snapshot: ${rel}`);
    if (stat.nlink > 1n && stat.ino !== 0n) linked.add(inode);
    const data = readFileSync(full);
    chunks.push(ustarHeader(rel, { mode: 0o644, size: data.length, type: "0" }), data, Buffer.alloc((BLOCK - (data.length % BLOCK)) % BLOCK));
  }
  chunks.push(Buffer.alloc(BLOCK * 2));
  const length = chunks.reduce((sum, chunk) => sum + chunk.length, 0);
  chunks.push(Buffer.alloc((RECORD - (length % RECORD)) % RECORD));
  return Buffer.concat(chunks);
}

/** Single-threaded zstd at a fixed level; an uncompressed tar, with the same manifest contract, when Node has none. */
function compress(tar) {
  if (typeof zlib.zstdCompressSync !== "function") return { bytes: tar, suffix: ".tar" };
  return { bytes: zlib.zstdCompressSync(tar, { params: { [zlib.constants.ZSTD_c_compressionLevel]: ZSTD_LEVEL } }), suffix: ".tar.zst" };
}

const sortKeys = (value) => {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.keys(value).sort().map((key) => [key, sortKeys(value[key])]));
};
// Sorted keys, two-space indent, non-ASCII escaped, one trailing newline: the bytes do not depend on the host.
const manifestText = (manifest) =>
  `${JSON.stringify(sortKeys(manifest), null, 2).replace(/[\u007f-\uffff]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, "0")}`)}\n`;

/** Generate the corresponding-source archive and manifest for one row. */
export function buildArchive(row, repoRoot, outDir) {
  validateRow(row, repoRoot);
  const { bytes, suffix } = compress(buildDeterministicTar(realResolve(repoRoot, row.source_root)));
  const stem = `${row.component}-${row.version}-${row.target}`;
  const manifest = {
    schema_version: 1,
    component: row.component,
    version: row.version,
    target: row.target,
    source_root: row.source_root,
    source_revision: row.source_revision,
    configure_args: row.configure_args,
    patches: row.patches,
    source_sha256: sha256(bytes),
    binary_sha256: row.binary_sha256,
    notice_path: row.notice_path,
    archive: `${stem}${suffix}`,
    compression: suffix === ".tar.zst" ? "zstd-level-3" : "tar-only-fallback",
    generator: GENERATOR,
  };
  mkdirSync(outDir, { recursive: true });
  writeFileSync(path.join(outDir, manifest.archive), bytes);
  writeFileSync(path.join(outDir, `${stem}.manifest.json`), manifestText(manifest));
  return manifest;
}

const USAGE = "usage: right-release corresponding-source --manifest <rows.json> [--out <dir>] [--repo-root <dir>] [--component <name>]";

/** The command: 0 built, 1 a row or the manifest is refused, 2 bad arguments. */
export function main(argv, { log = console.log, error = console.error } = {}) {
  let options;
  try {
    options = parseArgs({
      args: argv,
      options: { manifest: { type: "string" }, out: { type: "string", default: "runtime-source" }, "repo-root": { type: "string", default: "." }, component: { type: "string" } },
    }).values;
    if (!options.manifest) throw new Error("--manifest is required");
  } catch (problem) {
    error(`${problem.message}\n${USAGE}`);
    return 2;
  }
  try {
    const rows = JSON.parse(readFileSync(options.manifest, "utf8"))?.rows;
    if (!Array.isArray(rows) || rows.length === 0) {
      error("FAIL: manifest contains no binary-runtime rows");
      return 1;
    }
    let built = 0;
    for (const row of rows) {
      // Refused before the component filter: a row that cannot be read may be the one asked for.
      if (row === null || typeof row !== "object" || Array.isArray(row)) throw new Error("every row must be an object");
      if (options.component && row.component !== options.component) continue;
      // Validated before its names go into the output path.
      validateRow(row, options["repo-root"]);
      const manifest = buildArchive(row, options["repo-root"], path.join(options.out, row.component, row.version));
      log(`OK: ${manifest.archive} source_sha256=${manifest.source_sha256}`);
      built += 1;
    }
    if (options.component && built === 0) {
      error(`FAIL: no row matched component '${options.component}'`);
      return 1;
    }
    return 0;
  } catch (problem) {
    error(`FAIL: ${problem.message}`);
    return 1;
  }
}

if (invokedDirectly(import.meta.url)) process.exit(main(process.argv.slice(2)));
