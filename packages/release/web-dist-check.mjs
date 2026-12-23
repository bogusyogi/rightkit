#!/usr/bin/env node
// Checks a sealed static dist against its own build-manifest.json: every file is listed with its hash, and index.html
// holds no inline script and no URL from another origin. Writes the manifest's SHA-256 beside it.
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { invokedDirectly } from "./invoked-directly.mjs";

const sha256 = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");

// Regular files only, as `find -type f`: a symlink is neither followed nor counted, so a listed one is refused.
function filesUnder(root, dir = "") {
  return readdirSync(path.join(root, dir), { withFileTypes: true }).flatMap((entry) => {
    const name = dir + entry.name;
    if (entry.isDirectory()) return filesUnder(root, `${name}/`);
    return entry.isFile() && !entry.name.startsWith("build-manifest.json") ? [name] : [];
  });
}

/** Throws on the first failed check; returns the `<sha256>  build-manifest.json` line it wrote. */
export function checkStaticDist(dist) {
  const fail = (message) => { throw new Error(message); };
  const read = (name, message) => {
    try { return readFileSync(path.join(dist, name), "utf8"); } catch { return fail(message); }
  };
  const { files } = JSON.parse(read("build-manifest.json", "no build-manifest.json in dist"));
  if (!Array.isArray(files) || files.length === 0) fail("a file does not match the manifest: the manifest lists no files");
  for (const entry of files) {
    let actual;
    try { actual = sha256(path.join(dist, entry.path)); } catch { actual = undefined; }
    if (actual === undefined || actual !== String(entry.sha256).toLowerCase()) fail(`a file does not match the manifest: ${entry.path}`);
  }
  const found = filesUnder(dist).sort();
  const listed = files.map((entry) => entry.path).sort();
  if (found.length !== listed.length || found.some((name, i) => name !== listed[i])) {
    const unlisted = found.filter((name) => !listed.includes(name));
    const absent = listed.filter((name) => !found.includes(name));
    fail(`the manifest does not list exactly what is in dist (unlisted: ${unlisted.join(", ") || "none"}; listed only: ${absent.join(", ") || "none"})`);
  }
  const page = read("index.html", "no CSP in index.html");
  // Line by line, as grep reads: `<script src=...>` closed on the next line is not inline script.
  if (page.split("\n").some((text) => /<script[^>]*>[^<]/.test(text))) fail("inline script in index.html");
  if (/(src|href)="https?:\/\//.test(page)) fail("third-party URL in index.html");
  if (!page.includes("Content-Security-Policy")) fail("no CSP in index.html");
  if (!read("_headers", "no frame-ancestors in _headers").includes("frame-ancestors")) fail("no frame-ancestors in _headers");
  const result = `${sha256(path.join(dist, "build-manifest.json"))}  build-manifest.json\n`;
  writeFileSync(path.join(dist, "build-manifest.json.sha256"), result);
  return result;
}

if (invokedDirectly(import.meta.url)) {
  const [flag, dist, ...rest] = process.argv.slice(2);
  if (flag !== "--dist" || !dist || rest.length) {
    console.error("usage: node web-dist-check.mjs --dist <dir>");
    process.exit(2);
  }
  try {
    process.stdout.write(checkStaticDist(dist));
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
