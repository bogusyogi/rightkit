import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { SECRET_PATTERNS } from "./publish-cargo.mjs";

export const COMPILE_INPUTS_CANONICAL = ".rustright/compile-inputs.json";
export const COMPILE_INPUTS_LEGACY = ".rightkit/compile-inputs.json";
export const COMPILE_INPUT_DECLARATIONS = Object.freeze([COMPILE_INPUTS_CANONICAL, COMPILE_INPUTS_LEGACY]);
export const MAX_DECLARATION_BYTES = 4 * 1024 * 1024;

export class SnapshotRequestError extends Error {
  constructor(code, message) { super(message); this.name = "SnapshotRequestError"; this.code = code; }
}
const fail = (code, message) => { throw new SnapshotRequestError(code, message); };


const lstatOrNull = (p) => { try { return fs.lstatSync(p); } catch (e) { if (e.code === "ENOENT") return null; throw e; } };

export const DECLARED_INPUT_PLATFORMS = Object.freeze({ darwin: "mac", win32: "win", linux: "linux" });

export function readDeclaredInputs(snapshotRoot, { platform = process.platform } = {}) {
  let file = null; let at = null; let meta = null;
  for (const candidate of COMPILE_INPUT_DECLARATIONS) {
    let here = snapshotRoot; let found = true;
    for (const part of candidate.split("/")) {
      here = path.join(here, part);
      const m = lstatOrNull(here);
      if (m === null) { found = false; break; }
      if (m.isSymbolicLink()) fail("declared-inputs", `${candidate} runs through a link at ${here}`);
      meta = m;
    }
    if (found) { file = candidate; at = here; break; }
  }
  if (file === null) return [];
  if (!meta.isFile()) fail("declared-inputs", `${file} is not a regular file`);
  if (meta.size > MAX_DECLARATION_BYTES) fail("declared-inputs", `${file} is larger than ${MAX_DECLARATION_BYTES} bytes`);
  let value;
  try { value = JSON.parse(fs.readFileSync(at, "utf8")); } catch (e) { fail("declared-inputs", `${file} is not JSON (${e.message})`); }
  if (!value || typeof value !== "object" || !Array.isArray(value.inputs)) fail("declared-inputs", `${file}: \`inputs\` must be a list of paths`);
  const host = DECLARED_INPUT_PLATFORMS[platform] ?? platform;
  const kept = [];
  for (const entry of value.inputs) {
    let input = entry;
    if (entry && typeof entry === "object" && !Array.isArray(entry)) {
      const extra = Object.keys(entry).filter((k) => k !== "path" && k !== "platforms");
      if (extra.length) fail("declared-inputs", `${file}: an input object has only path and platforms (found ${extra.join(", ")})`);
      const names = Object.values(DECLARED_INPUT_PLATFORMS);
      if (!Array.isArray(entry.platforms) || !entry.platforms.length || entry.platforms.some((x) => !names.includes(x))) fail("declared-inputs", `${file}: ${JSON.stringify(entry.path)}: platforms must be a non-empty list of ${names.join(", ")}`);
      input = entry.path;
    }
    if (typeof input !== "string" || !input) fail("declared-inputs", `${file}: every input is a non-empty relative path`);
    const here = !(entry && typeof entry === "object") || entry.platforms.includes(host);
    const components = input.split(/[\\/]/);
    if (path.isAbsolute(input) || path.posix.isAbsolute(input) || path.win32.isAbsolute(input) || components.some((c) => c === "" || c === "." || c === "..")) fail("declared-inputs", `${file}: ${input} is not a plain relative path inside the snapshot`);
    if (components.some((c) => c.toLowerCase() === ".git")) fail("declared-inputs", `${file}: ${input} is inside .git; repository metadata is never a compile input`);
    for (const declaration of COMPILE_INPUT_DECLARATIONS) {
      const parts = declaration.split("/");
      if (components.length <= parts.length && components.every((c, i) => c === parts[i])) fail("declared-inputs", `${file}: ${input} overlaps the declaration file itself (${declaration})`);
    }
    if (here) kept.push(input);
  }
  return kept;
}


export const COMPILE_INPUTS_FILE = COMPILE_INPUTS_CANONICAL;

function inputFiles(root, input) {
  const out = [];
  const walk = (abs, name) => {
    const st = fs.lstatSync(abs);
    if (st.isSymbolicLink()) throw new Error(`declared compile input holds a symbolic link at ${name}`);
    if (st.isDirectory()) {
      for (const child of fs.readdirSync(abs).sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)))) walk(path.join(abs, child), `${name}/${child}`);
    } else if (st.isFile()) out.push({ name, abs });
  };
  walk(path.join(root, input), input);
  return out;
}

export function judgeCompileInputs(root, { spawn = spawnSync, execPath = process.execPath } = {}) {
  const findings = []; const missing = [];
  let declared;
  try { declared = readDeclaredInputs(root); } catch (e) { if (e instanceof SnapshotRequestError) return { inputs: [], findings: [e.message], missing, malformed: e.message }; throw e; }
  if (declared.length === 0) return { inputs: [], findings, missing, malformed: null };
  const inputs = [];
  for (const input of declared) {
    let files;
    try { files = inputFiles(root, input.split(/[\\/]/).join("/")); } catch (e) { const finding = `${input}: ${e.code === "ENOENT" ? "missing from the snapshot" : e.message}`; findings.push(finding); if (e.code === "ENOENT") missing.push(finding); continue; }
    const hash = crypto.createHash("sha256");
    for (const f of files) {
      const bytes = fs.readFileSync(f.abs);
      hash.update(f.name); hash.update(Buffer.from([0])); hash.update(bytes); hash.update(Buffer.from([0]));
      const text = bytes.toString("utf8");
      if (SECRET_PATTERNS.some((pattern) => pattern.test(text))) findings.push(`${f.name}: holds a secret (token or private key pattern)`);
      if (/\.(m|c)?js$/.test(f.name)) {
        const r = spawn(execPath, ["--check", f.abs], { encoding: "utf8" });
        if (r.status !== 0) findings.push(`${f.name}: does not parse (${String(r.stderr ?? "").split("\n").find((l) => /Error/.test(l))?.trim() ?? `node --check exit ${r.status}`})`);
      }
      if (/\.json$/.test(f.name)) {
        try { JSON.parse(text); } catch (e) { findings.push(`${f.name}: invalid JSON (${e.message})`); }
      }
    }
    inputs.push({ path: input, sha256: hash.digest("hex"), files: files.length });
  }
  return { inputs, findings, missing, malformed: null };
}
