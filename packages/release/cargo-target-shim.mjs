#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { createHash, randomBytes } from "node:crypto";
import { spawnSync } from "./background-process.mjs";
import { spawnBrokerClient } from "./broker-client.mjs";
import { fileURLToPath } from "node:url";
import { CARGO_REFUSAL_STATUS, SCAN_TOKEN_ENV, appendLedger } from "./cargo-ledger.mjs";
import { carriedScanRefusal } from "./snapshot-metadata.mjs";
import { runSeamCargoCall, seamEnvPresent } from "./seam-broker.mjs";

export const SHIM_MAP_SCHEMA = "rightkit.cargo-target-shim/3";
export const SHIM_REFUSAL_STATUS = CARGO_REFUSAL_STATUS;
const COMPILE = new Set(["build", "b", "check", "c", "test", "t", "bench", "run", "r", "doc", "d", "rustc", "rustdoc", "clippy", "metadata", "package"]);
const LOCKED = new Set(["fetch", "tree", "pkgid", "verify-project", "read-manifest", "locate-project", "deny"]);
const LOCKFILE = new Set(["fmt", "audit"]);
const PLUGIN = new Set(["deny", "audit"]);
const BOUND = new Set([...COMPILE, ...LOCKED, ...LOCKFILE]);
const PASSTHROUGH = new Set(["version", "help"]);
export const WRAPPER_COMMANDS = Object.freeze({ get bound() { return [...BOUND]; }, get passthrough() { return [...PASSTHROUGH]; } });
const ALIASES = Object.freeze({ b: "build", c: "check", t: "test", r: "run", d: "doc" });
export function expandCargoAliases(argv) {
  const out = [...argv];
  const at = cargoCommandIndex(out);
  if (at !== null && Object.hasOwn(ALIASES, out[at])) out[at] = ALIASES[out[at]];
  return out;
}
const BROKER_VALUE_GLOBALS = new Set(["--manifest-path", "--config", "-C", "-Z", "--color", "--target-dir"]);
const BROKER_PLAIN_GLOBALS = new Set(["--locked", "--frozen", "--offline", "--quiet", "-q", "--verbose", "-v"]);
const BROKER_VERSION_FLAGS = new Set(["--version", "-V", "-vV"]);
export function cargoCommandIndex(argv) {
  let i = 0;
  while (i < argv.length) {
    const v = argv[i];
    i += 1;
    if (v === "--") break;
    if (v.startsWith("+") && v.length > 1) continue;
    if (BROKER_VERSION_FLAGS.has(v)) return i - 1;
    if (BROKER_VALUE_GLOBALS.has(v)) { i += 1; continue; }
    if (BROKER_PLAIN_GLOBALS.has(v)) continue;
    if (v.startsWith("-")) continue;
    return i - 1;
  }
  return null;
}
const VERSION_PROBES = Object.freeze([["-V"], ["--version"], ["-vV"], ["-Vv"], ["--version", "--verbose"], ["-V", "--verbose"], ["-v", "-V"], ["version"]]);
const CARRIED_SHAPE = new Set(["metadata", "deny", "audit", "fmt"]);
export const DIRECT_ROUTE_RELEASE_FLOOR = "0.6.34";
export const READ_ONLY_DIRECT = Object.freeze(new Set(["metadata", "fetch", "tree", "pkgid", "verify-project", "read-manifest", "locate-project", "deny", "audit", "fmt"]));
export function readOnlyCargo(args) {
  const sub = cargoSubcommandOf(args);
  return READ_ONLY_DIRECT.has(sub) || (sub === "package" && args.includes("--list"));
}
export function directCargoShape(words) {
  return /^[a-z]/.test(words?.[0] ?? "") && readOnlyCargo(words) && carriedScanRefusal(words) === null
    && (words[0] !== "package" || (words.includes("--list") && (words.includes("--locked") || words.includes("--frozen"))));
}
export function cargoSubcommandOf(args) {
  for (let i = args[0]?.startsWith("+") ? 1 : 0; i < args.length; i += 1) {
    const w = args[i];
    if (w === "--") return null;
    if (GLOBAL_VALUE.has(w)) { i += 1; continue; }
    if (!w.startsWith("-")) return ALIASES[w] ?? w;
  }
  return null;
}
const insideOf = (child, parent) => { const rel = path.relative(parent, child); return rel === "" || !(rel === ".." || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)); };
const GLOBAL_VALUE = new Set(["--color", "--explain"]);
const REDIRECT = /^(--config|-Z|-C)(=|$)|^-[A-Za-z]*[CZ]/;

const refusal = (code, message) => ({ refuse: { code, message } });

export function decideCargoInvocation({ args, cwd, env, map, locate, realpath = (p) => fs.realpathSync.native(p), exists = fs.existsSync }) {
  const words = [...args];
  const toolchain = words[0]?.startsWith("+") ? words[0] : null;
  const withCargo = (e) => (map.shim ? { ...e, CARGO: map.shim } : e);
  let i = toolchain ? 1 : 0;
  let sub = null;
  for (; i < words.length; i += 1) {
    const w = words[i];
    if (w === "--") break;
    if (REDIRECT.test(w)) return refusal("RK_CARGO_REDIRECT", `\`cargo ${words.join(" ")}\` passes ${w}, which moves its working directory, configuration or output; a snapshot compile's outputs must be the checkout's`);
    if (GLOBAL_VALUE.has(w)) { i += 1; continue; }
    if (w.startsWith("-")) continue;
    sub = w;
    break;
  }
  const broker = map.mode === "broker";
  if (broker && sub !== null && Object.hasOwn(ALIASES, sub)) { words[i] = ALIASES[sub]; sub = ALIASES[sub]; }
  const end = sub === null ? -1 : words.indexOf("--", i + 1);
  const own = sub === null ? [] : words.slice(i + 1, end < 0 ? undefined : end);
  const globals = words.slice(toolchain ? 1 : 0, sub === null ? undefined : i);
  if (sub === "fmt" && !own.includes("--check")) return refusal("RK_CARGO_UNBOUND_COMMAND", "`cargo fmt` without --check rewrites tracked files; a snapshot compile changes no file of the commit");
  if (sub === null || PASSTHROUGH.has(sub)) {
    if (broker && !VERSION_PROBES.some((probe) => probe.length === words.length && probe.every((w, k) => w === words[k]))) {
      let inside = true;
      try { if (map.broker?.snapshot?.path) inside = insideOf(realpath(cwd), realpath(map.broker.snapshot.path)); } catch { inside = true; }
      if (inside) return refusal("RK_CARGO_BROKER_UNCARRIED", `\`cargo ${words.join(" ")}\` reads no workspace but is not a version probe; the broker refuses an uncarried call inside the snapshot (only ${VERSION_PROBES.map((p) => p.join(" ")).join(", ")}), so it is never sent`);
    }
    return { exec: { args: words, env: withCargo({ ...env }) } };
  }
  if (!BOUND.has(sub)) return refusal("RK_CARGO_UNBOUND_COMMAND", `\`cargo ${sub}\` is not a command a snapshot compile binds (${[...BOUND].join(", ")}; or ${[...PASSTHROUGH].join(", ")}, which read no workspace): an alias, plugin, clean, install, publish or lock rewrite is refused`);
  if (broker && CARRIED_SHAPE.has(sub)) {
    const shaped = i === 0 ? carriedScanRefusal(words, { checkout: map.broker?.checkout ?? null }) : `a +toolchain or global option before \`${sub}\` is not carried`;
    if (shaped !== null) return refusal("RK_CARGO_BROKER_READ_ONLY_SHAPE", `\`cargo ${words.join(" ")}\` is not a shape the broker carries (${shaped})`);
  }
  if (LOCKED.has(sub) && ![...globals, ...own].some((w) => w === "--locked" || w === "--frozen")) return refusal("RK_CARGO_UNBOUND_COMMAND", `\`cargo ${sub}\` without --locked or --frozen may write a Cargo.lock; a snapshot compile changes no file of the commit and writes nothing outside its bound outputs`);
  if (!PLUGIN.has(sub)) for (const w of own) if (REDIRECT.test(w)) return refusal("RK_CARGO_REDIRECT", `\`cargo ${sub}\` passes ${w}, which moves its working directory, configuration or output; a snapshot compile's outputs must be the checkout's`);
  const valueOf = (name) => {
    const at = own.findIndex((w) => w === name || w.startsWith(`${name}=`));
    if (at < 0) return undefined;
    return own[at].includes("=") ? own[at].slice(name.length + 1) : (own[at + 1] ?? "");
  };
  const manifestPath = valueOf("--manifest-path");
  if (broker && manifestPath !== undefined) return refusal("RK_CARGO_BROKER_MANIFEST_PATH", `\`cargo ${sub}\` passes --manifest-path; a broker call runs from the workspace's own directory (the client refuses to rewrite the invocation), so run it there`);
  if (broker && valueOf("--target-dir") !== undefined) return refusal("RK_CARGO_REDIRECT", `\`cargo ${sub}\` passes --target-dir; the broker pins a snapshot compile's output directory`);
  let workspace;
  try {
    const manifest = locate(manifestPath === undefined ? null : path.resolve(cwd, manifestPath), cwd, toolchain);
    if (typeof manifest !== "string" || !path.isAbsolute(manifest)) throw new Error(`locate-project reported ${JSON.stringify(manifest)}`);
    workspace = realpath(path.dirname(manifest));
  } catch (error) {
    return refusal("RK_CARGO_UNBOUND_WORKSPACE", `\`cargo ${sub}\` from ${cwd}${manifestPath === undefined ? "" : ` (--manifest-path ${manifestPath})`}: its Cargo workspace cannot be resolved (${error.message}); a snapshot compile's outputs must be the checkout's`);
  }
  const targetDir = Object.hasOwn(map.workspaces ?? {}, workspace) ? map.workspaces[workspace] : null;
  if (!targetDir) return refusal("RK_CARGO_UNBOUND_WORKSPACE", `\`cargo ${sub}\` builds the Cargo workspace ${workspace}, which is not one this snapshot compile resolved (${Object.keys(map.workspaces ?? {}).join(", ") || "none"}); its outputs would not be the checkout's`);
  if (LOCKFILE.has(sub) && !exists(path.join(workspace, "Cargo.lock"))) return refusal("RK_CARGO_UNBOUND_COMMAND", `\`cargo ${sub}\` has no --locked, and workspace ${workspace} has no committed Cargo.lock it would only read; it may write one`);
  if (broker) return { exec: { args: words, env: { ...env }, workspace, checkoutWorkspace: targetDir } };
  const explicit = valueOf("--target-dir");
  if (explicit !== undefined && path.resolve(cwd, explicit) !== targetDir) return refusal("RK_CARGO_REDIRECT", `\`cargo ${sub}\` passes --target-dir ${explicit}; workspace ${workspace} writes only to the checkout's ${targetDir}`);
  return { exec: { args: words, env: withCargo({ ...env, CARGO_TARGET_DIR: targetDir, CARGO_BUILD_TARGET_DIR: targetDir }), workspace, targetDir } };
}

export const TRAMPOLINE_SCHEMA = "rustright.gate-trampoline/1";
const sha256File = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const probeTrampoline = (exe) => {
  const r = spawnSync(exe, ["trampoline-capability"], { encoding: "utf8", windowsHide: true });
  return r.status === 0 ? String(r.stdout ?? "").trim() : `exit ${r.status ?? r.signal ?? r.error?.message}`;
};
export function installCargoShim({ base, snapshotRoot, targetDirs, broker = null, realCargo, node = process.execPath, platform = process.platform, realpath = (p) => fs.realpathSync.native(p), onDir = () => {}, write = (file, text, mode) => fs.writeFileSync(file, text, { mode }), copyFile = (from, to) => fs.copyFileSync(from, to), hashFile = sha256File, probe = probeTrampoline }) {
  if (platform === "win32" && !broker) throw Object.assign(new Error("the runtime cargo wrapper needs a POSIX host or a Windows broker host: a Windows child finds only an .exe on PATH"), { code: "RK_CARGO_SHIM_UNSUPPORTED" });
  const trampoline = platform === "win32";
  if (trampoline && (typeof broker.section?.client !== "string" || !path.win32.isAbsolute(broker.section.client))) throw Object.assign(new Error(`a Windows broker wrapper needs the absolute RustRight client (${JSON.stringify(broker.section?.client)})`), { code: "RK_CARGO_SHIM_UNSUPPORTED" });
  const clientSha256 = trampoline ? hashFile(broker.section.client) : null;
  const mode = broker ? "broker" : "direct";
  if (mode === "direct" && (typeof realCargo !== "string" || !path.isAbsolute(realCargo))) throw Object.assign(new Error(`no absolute cargo to wrap (${JSON.stringify(realCargo)})`), { code: "RK_CARGO_SHIM_UNSUPPORTED" });
  if (mode === "broker" && ((realCargo !== null && realCargo !== undefined && !path.isAbsolute(realCargo)) || !broker.section || !broker.checkoutDirs)) throw Object.assign(new Error("a broker wrapper needs the gate's checkout map and broker section"), { code: "RK_CARGO_SHIM_UNSUPPORTED" });
  const workspaces = {};
  for (const [cargoDir, targetDir] of Object.entries(broker ? broker.checkoutDirs : targetDirs ?? {})) workspaces[realpath(path.join(snapshotRoot, ...(cargoDir === "." ? [] : cargoDir.split("/"))))] = targetDir;
  const self = fileURLToPath(import.meta.url);
  const sorted = Object.fromEntries(Object.entries(workspaces).sort(([a], [b]) => (a < b ? -1 : 1)));
  const identityHash = createHash("sha256").update(JSON.stringify({ realCargo: realCargo ?? null, node, workspaces: sorted, ...(broker ? { mode, section: broker.section } : {}) })).update(fs.readFileSync(self));
  if (broker) for (const name of ["seam-broker.mjs", "gate-seam.mjs", "snapshot-metadata.mjs", "cargo-ledger.mjs"]) identityHash.update(fs.readFileSync(new URL(`./${name}`, import.meta.url)));
  if (trampoline) identityHash.update(`\0client:${clientSha256}`);
  const identity = identityHash.digest("hex");
  const dir = path.join(base, `rk-cargo-shim-${identity.slice(0, 16)}`);
  const bin = path.join(dir, "bin");
  const shim = path.join(bin, trampoline ? "cargo.exe" : "cargo");
  const mapFile = path.join(dir, "cargo-target-map.json");
  const ledgerDir = path.join(dir, `ledger-${process.pid}-${randomBytes(6).toString("hex")}`);
  onDir(dir);
  try {
    fs.mkdirSync(bin, { recursive: true });
    fs.mkdirSync(ledgerDir, { recursive: true, mode: 0o700 });
    const quote = (s) => `'${String(s).replaceAll("'", "'\\''")}'`;
    const put = (file, text, mode) => { const tmp = `${file}.${process.pid}.tmp`; write(tmp, text, mode); fs.renameSync(tmp, file); };
    const sentinel = mode === "broker" || Object.keys(sorted).length > 1 ? path.join(dir, "unbound") : null;
    const section = broker ? { ...broker.section, sentinel } : null;
    put(mapFile, `${JSON.stringify({ schema: SHIM_MAP_SCHEMA, mode, identity, realCargo: realCargo ?? null, shim, ledgerDir, workspaces: sorted, ...(section ? { broker: section } : {}) }, null, 2)}\n`, 0o644);
    if (trampoline) {
      const answer = probe(broker.section.client);
      if (answer !== TRAMPOLINE_SCHEMA) throw Object.assign(new Error(`the RustRight client ${broker.section.client} has no gate-trampoline mode (trampoline-capability answered ${JSON.stringify(answer)}, not ${TRAMPOLINE_SCHEMA}); install a RustRight runtime with rustright#215`), { code: "RK_CARGO_SHIM_UNSUPPORTED" });
      let alreadyInstalled = false;
      try { alreadyInstalled = fs.existsSync(shim) && hashFile(shim) === clientSha256; } catch {}
      if (!alreadyInstalled) {
        try { fs.chmodSync(shim, 0o666); } catch {}
        try { fs.rmSync(shim, { force: true }); } catch {}
        copyFile(broker.section.client, shim);
        try { fs.chmodSync(shim, 0o755); } catch {}
      }
      const copied = hashFile(shim);
      if (copied !== clientSha256) throw Object.assign(new Error(`the copy ${shim} hashes to ${copied}, not the client's ${clientSha256}`), { code: "RK_CARGO_SHIM_UNSUPPORTED" });
      const pin = (file) => ({ path: file, sha256: hashFile(file) });
      put(path.join(bin, "gate-trampoline.json"), `${JSON.stringify({ schema: TRAMPOLINE_SCHEMA, node: pin(node), module: pin(self), map: pin(mapFile) }, null, 2)}\n`, 0o644);
    } else put(shim, `#!/bin/sh\nexec ${quote(node)} ${quote(self)} --map ${quote(mapFile)} -- "$@"\n`, 0o755);
    return { dir, bin, shim, mapFile, ledgerDir, mode, workspaces: sorted, identity, sentinel };
  } catch (error) {
    fs.rmSync(dir, { recursive: true, force: true });
    throw error;
  }
}

export function shimScanEnv(env, installed) {
  const targets = Object.values(installed.workspaces);
  const pathKey = Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "PATH";
  return { ...env, [pathKey]: `${installed.bin}${path.delimiter}${env[pathKey] ?? ""}`, CARGO: installed.shim, ...(installed.mode !== "broker" && targets.length === 1 ? { CARGO_TARGET_DIR: targets[0] } : {}) };
}

export function locateWorkspaceByWalk(manifestPath, cwd, { read = (f) => fs.readFileSync(f, "utf8"), exists = fs.existsSync } = {}) {
  let nearest = null;
  for (let dir = manifestPath ? path.dirname(manifestPath) : cwd; ; dir = path.dirname(dir)) {
    const manifest = path.join(dir, "Cargo.toml");
    if (exists(manifest)) {
      nearest ??= manifest;
      let text = "";
      try { text = read(manifest); } catch { text = ""; }
      if (/^\s*\[workspace(?:\.[^\]]*)?\]/m.test(text)) return manifest;
    }
    if (path.dirname(dir) === dir) break;
  }
  if (nearest) return nearest;
  throw new Error("could not find `Cargo.toml` in the working directory or any parent");
}

export function readShimMap(file) {
  const map = JSON.parse(fs.readFileSync(file, "utf8"));
  if (map?.schema !== SHIM_MAP_SCHEMA) throw new Error(`schema ${JSON.stringify(map?.schema)}`);
  return map;
}

export function shimMapOfEnv(env = process.env, { read = readShimMap } = {}) {
  const cargo = env?.CARGO;
  if (typeof cargo !== "string" || !path.isAbsolute(cargo)) return null;
  let map;
  try { map = read(path.join(path.dirname(path.dirname(cargo)), "cargo-target-map.json")); } catch { return null; }
  return map?.mode === "direct" && map.shim === cargo && map.workspaces && typeof map.workspaces === "object" ? map : null;
}

export function runShim(argv, { env = process.env, cwd = process.cwd(), spawn = spawnSync, err = (m) => process.stderr.write(`${m}\n`) } = {}) {
  const sep = argv.indexOf("--");
  const mapAt = argv.indexOf("--map");
  if (mapAt < 0 || sep < 0 || mapAt > sep) { err("rightkit-gate: RK_CARGO_SHIM_ERROR: usage: cargo-target-shim.mjs --map <file> -- <cargo args>"); return SHIM_REFUSAL_STATUS; }
  let map;
  try { map = readShimMap(argv[mapAt + 1]); }
  catch (error) { err(`rightkit-gate: RK_CARGO_SHIM_ERROR: the cargo target map cannot be read (${error.message}); nothing ran`); return SHIM_REFUSAL_STATUS; }
  const words = argv.slice(sep + 1);
  const token = env[SCAN_TOKEN_ENV];
  const id = `${process.pid}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  const broker = map.mode === "broker";
  const seam = broker && seamEnvPresent(env);
  const base = { id, mode: seam ? "seam" : broker ? "broker" : "direct", cwd, argv: words, ...(seam ? { settled: false } : {}) };
  const unsent = seam ? { settled: true } : {};
  const record = (entry) => appendLedger(map.ledgerDir, token, entry);
  try { record({ ...base, status: "pending" }); } catch (error) { err(`rightkit-gate: RK_CARGO_LEDGER_ERROR: the call cannot be recorded (${error.message}); it does not run`); return SHIM_REFUSAL_STATUS; }
  const refuse = (why) => { record({ ...base, ...unsent, status: "refused", code: why.code, message: why.message }); err(`rightkit-gate: ${why.code}: ${why.message}`); return SHIM_REFUSAL_STATUS; };
  const locateEnv = { ...env, CARGO: map.realCargo };
  const locate = broker ? (manifestPath, from) => locateWorkspaceByWalk(manifestPath, from) : (manifestPath, from, toolchain) => {
    const r = spawn(map.realCargo, [...(toolchain ? [toolchain] : []), "locate-project", "--workspace", "--message-format", "plain", ...(manifestPath ? ["--manifest-path", manifestPath] : [])], { cwd: from, env: locateEnv, encoding: "utf8" });
    if (r.error) throw r.error;
    if (r.status !== 0) throw new Error(String(r.stderr || `exit ${r.status}`).trim().split(/\r?\n/).at(-1));
    return String(r.stdout).trim();
  };
  let decision;
  try { decision = decideCargoInvocation({ args: words, cwd, env, map, locate }); } catch (error) { return refuse({ code: "RK_CARGO_SHIM_ERROR", message: error.message }); }
  if (decision.refuse) return refuse(decision.refuse);
  if (broker && decision.exec.workspace && readOnlyCargo(decision.exec.args) && map.realCargo) {
    let scratch;
    try { scratch = fs.mkdtempSync(path.join(path.dirname(map.ledgerDir), "read-scratch-")); }
    catch (error) { return refuse({ code: "RK_CARGO_SHIM_ERROR", message: `cannot create a scratch target for a read-only call (${error.message})` }); }
    const { CARGO_TARGET_DIR: _bound, CARGO_BUILD_TARGET_DIR: _bound2, ...rest } = decision.exec.env ?? env; void _bound; void _bound2;
    let r;
    try { r = spawn(map.realCargo, decision.exec.args, { cwd, env: { ...rest, CARGO: map.realCargo, CARGO_TARGET_DIR: scratch }, stdio: "inherit" }); }
    finally { try { fs.rmSync(scratch, { recursive: true, force: true }); } catch {  } }
    if (r.error) return refuse({ code: "RK_CARGO_SHIM_ERROR", message: `${map.realCargo} did not start (${r.error.message})` });
    record({ ...base, ...unsent, status: "ran", direct: true, exit: r.status ?? null });
    return r.status ?? (r.signal ? 128 : SHIM_REFUSAL_STATUS);
  }
  if (seam && decision.exec.workspace) {
    const { result, ledger } = runSeamCargoCall(decision.exec.args, { cwd, env, stdio: "inherit", client: map.broker.client, spawnSync: spawn });
    if (result.stderr) err(String(result.stderr).replace(/\n$/, ""));
    try { record({ ...base, ...ledger }); } catch (error) { err(`rightkit-gate: RK_CARGO_LEDGER_ERROR: the seam call's outcome cannot be recorded (${error.message})`); return result.status === 0 ? SHIM_REFUSAL_STATUS : result.status; }
    return result.status;
  }
  if (broker && decision.exec.workspace) return refuse({ code: "RK_CARGO_NO_SEAM", message: `\`cargo ${words.join(" ")}\` compiles, and this environment carries neither RUSTRIGHT_GATE_COMMIT nor RUSTRIGHT_CLASS_A; nothing was sent` });
  const viaClient = broker && !map.realCargo;
  const command = viaClient ? map.broker.client : map.realCargo;
  const spawnOpts = { cwd, env: decision.exec.env, stdio: "inherit" };
  const r = viaClient ? spawnBrokerClient(spawn, command, ["cargo", ...decision.exec.args], spawnOpts, { platform: map.broker.platform }) : spawn(command, decision.exec.args, spawnOpts);
  if (r.error) return refuse({ code: "RK_CARGO_SHIM_ERROR", message: `${command} did not start (${r.error.message})` });
  record({ ...base, ...unsent, status: "ran", exit: r.status ?? null });
  return r.status ?? (r.signal ? 128 : SHIM_REFUSAL_STATUS);
}

const invokedAsWrapper = (() => { try { return Boolean(process.argv[1]) && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } })();
if (invokedAsWrapper) process.exit(runShim(process.argv.slice(2)));
