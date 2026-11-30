import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { MessageChannel, Worker, receiveMessageOnPort } from "node:worker_threads";
import { fileURLToPath } from "node:url";
import { resolveManagedRoots } from "./managed-roots.mjs";
import { createChangeLedger } from "./snapshot-changes.mjs";

const SELF = fileURLToPath(import.meta.url);
const SCHEMA = "rightkit.gate-serve/1";
const COOKIE_PREFIX = "0000000000000000.gate-serve-cookie-";
export function changeHelperPath({ platform = process.platform, exists = fs.existsSync } = {}) {
  const file = fileURLToPath(new URL(`./bin/${platform}/rightkit-gate-watch${platform === "win32" ? ".exe" : ""}`, import.meta.url));
  return exists(file) ? file : null;
}
const SERVER_MODULES = [SELF, fileURLToPath(new URL("./managed-roots.mjs", import.meta.url)), fileURLToPath(new URL("./snapshot-changes.mjs", import.meta.url)), ...(changeHelperPath() ? [changeHelperPath()] : [])];
const IDENTITY = (() => { try { const h = crypto.createHash("sha256"); for (const f of SERVER_MODULES) { h.update(path.basename(f)); h.update("\0"); h.update(fs.readFileSync(f)); h.update("\0"); } return h.digest("hex").slice(0, 16); } catch { return "unknown"; } })();

function dataRoot(env = process.env) { return resolveManagedRoots({ env, platform: process.platform }).gateRoot; }
export function socketPath(env = process.env) {
  if (process.platform === "win32") return `\\\\.\\pipe\\rightkit-gate-serve-${(os.userInfo().username || "user").replace(/[^A-Za-z0-9_-]/g, "_")}-${IDENTITY}`;
  return path.join(dataRoot(env), "gate-serve", `serve-${IDENTITY.slice(0, 8)}.sock`);
}

export async function serve({ root, idleMs = Number(process.env.RK_GATE_SERVE_IDLE_MS ?? 30 * 60 * 1000), log = () => {}, listenOn = null, helper = (() => { const file = changeHelperPath(); return file ? { command: file, args: [] } : null; })() } = {}) {
  const watchedRoot = fs.realpathSync(root);
  const generation = new Map();
  const proven = new Map();
  const treeBase = new Map();
  const cargoAnswers = new Map();
  let watcher = null; let healthy = false; let cookieSeq = 0;
  const cookies = new Map();
  const keyOf = (rel) => { const base = String(rel ?? "").split(/[\\/]/)[0]; return /^[0-9a-f]{16}$/.test(base) ? base : null; };
  let floor = 0;
  const genOf = (key) => floor + (generation.get(key) ?? 0);
  const bumpAll = () => { floor += 1; proven.clear(); treeBase.clear(); };
  const onEvent = (type, filename) => {
    if (filename == null) { bumpAll(); return; }
    const name = String(filename);
    const base = name.split(/[\\/]/)[0];
    if (base.startsWith(COOKIE_PREFIX)) { const r = cookies.get(base); if (r) { cookies.delete(base); r(); } return; }
    const key = keyOf(name);
    if (key === null) { if (/^[0-9a-f]{16}\./.test(base) || name === path.basename(watchedRoot)) return; bumpAll(); return; }
    generation.set(key, (generation.get(key) ?? 0) + 1);
    proven.delete(key);
    treeBase.get(key)?.ledger.touch(type, name.split(/[\\/]/).slice(1).join("/"));
  };
  let changeSource = helper ? "starting" : "node-fs-watch";
  const startWatch = () => {
    try {
      watcher = fs.watch(watchedRoot, { recursive: true, persistent: true }, onEvent);
      watcher.on("error", (error) => { log(`watcher error: ${error?.message ?? error}; every proof dropped, restarting the watch`); healthy = false; bumpAll(); try { watcher.close(); } catch {  } setTimeout(startWatch, 200); });
      healthy = true;
    } catch (error) { healthy = false; log(`cannot watch ${watchedRoot}: ${error?.message ?? error}`); setTimeout(startWatch, 1000); }
  };
  let helperChild = null; let helperStarts = 0;
  const helperListed = new Set(); const listWaiters = new Map();
  const dropUnlisted = () => { floor += 1; proven.clear(); for (const k of [...treeBase.keys()]) if (!helperListed.has(k)) treeBase.delete(k); };
  const onHelper = (m) => {
    if (!m || typeof m.t !== "string") return;
    if (m.t === "ready") { healthy = true; changeSource = typeof m.source === "string" && m.source ? m.source : "fsindex,file-watch"; return; }
    if (m.t === "change" || m.t === "rename") { if (typeof m.p === "string" && m.p) onEvent(m.t, m.p); return; }
    if (m.t === "indexed") { if (typeof m.key === "string") { helperListed.add(m.key); for (const r of listWaiters.get(m.key) ?? []) r(true); listWaiters.delete(m.key); } return; }
    if (m.t === "overflow") { dropUnlisted(); return; }
    if (m.t === "error") log(`change helper: ${m.message}`);
  };
  const startHelper = () => {
    helperStarts += 1;
    let child;
    try { child = spawn(helper.command, [...(helper.args ?? []), watchedRoot], { stdio: ["pipe", "pipe", "ignore"], windowsHide: true }); }
    catch (error) { log(`cannot start the change helper: ${error?.message ?? error}; using Node's watcher`); changeSource = "node-fs-watch"; startWatch(); return; }
    helperChild = child; let buf = "";
    const lost = (why) => {
      if (helperChild !== child) return;
      helperChild = null; healthy = false; helperListed.clear();
      for (const w of listWaiters.values()) for (const r of w) r(false);
      listWaiters.clear(); bumpAll();
      if (helperStarts >= 3) { log(`change helper ended (${why}) ${helperStarts} times; every proof dropped; using Node's watcher`); changeSource = "node-fs-watch"; startWatch(); }
      else { log(`change helper ended (${why}); every proof dropped; starting it again`); setTimeout(startHelper, 300); }
    };
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (d) => { buf += d; for (let nl = buf.indexOf("\n"); nl >= 0; nl = buf.indexOf("\n")) { const text = buf.slice(0, nl); buf = buf.slice(nl + 1); let m = null; try { m = JSON.parse(text); } catch { m = null; } if (helperChild === child) onHelper(m); } });
    child.stdin.on("error", () => {});
    child.on("error", (error) => lost(error?.message ?? "error"));
    child.on("exit", (code, signal) => lost(signal ? `signal ${signal}` : `exit ${code}`));
  };
  const listed = (key) => {
    if (!helperChild) return Promise.resolve(changeSource === "node-fs-watch");
    if (helperListed.has(key)) return Promise.resolve(true);
    return new Promise((resolve) => {
      const waiting = listWaiters.get(key) ?? []; waiting.push(resolve); listWaiters.set(key, waiting);
      if (waiting.length === 1) { try { helperChild.stdin.write(`${key}\n`); } catch { resolve(false); } }
      setTimeout(() => resolve(false), 30_000).unref?.();
    });
  };
  if (helper) startHelper(); else startWatch();
  const cookieSync = (timeoutMs = 2000) => new Promise((resolve) => {
    if (!healthy) { resolve(false); return; }
    const name = `${COOKIE_PREFIX}${process.pid}-${++cookieSeq}`;
    const file = path.join(watchedRoot, name);
    const timer = setTimeout(() => { cookies.delete(name); try { fs.rmSync(file, { force: true }); } catch {  } resolve(false); }, timeoutMs);
    cookies.set(name, () => { clearTimeout(timer); try { fs.rmSync(file, { force: true }); } catch {  } resolve(true); });
    try { fs.writeFileSync(file, String(Date.now())); } catch { clearTimeout(timer); cookies.delete(name); resolve(false); }
  });
  let lastRequest = Date.now();
  const answers = new Map(); const ANSWER_MAX_ENTRIES = 512; const ANSWER_MAX_BYTES = 1 << 20;
  const handle = async (req) => {
    lastRequest = Date.now();
    if (req?.schema !== SCHEMA) return { ok: false, why: "schema" };
    if (req.identity !== IDENTITY) { setTimeout(() => process.exit(0), 50); return { ok: false, why: "gate code changed; the server exits" }; }
    if (req.op === "stop") { setTimeout(() => process.exit(0), 50); return { ok: true, stopping: true, pid: process.pid }; }
    if (req.op === "status") return { ok: true, healthy, changeSource, root: watchedRoot, proven: [...proven].map(([k, v]) => ({ key: k, tree: v.tree })), pid: process.pid, identity: IDENTITY };
    if (req.op === "answer-get" || req.op === "answer-put") {
      if (typeof req.key !== "string" || !/^[0-9a-f]{64}$/.test(req.key)) return { ok: false, why: "bad answer key" };
      if (req.op === "answer-get") return { ok: true, value: answers.get(req.key) ?? null };
      if (typeof req.value !== "string" || req.value.length > ANSWER_MAX_BYTES) return { ok: false, why: "bad answer value" };
      answers.delete(req.key);
      if (answers.size >= ANSWER_MAX_ENTRIES) answers.delete(answers.keys().next().value);
      answers.set(req.key, req.value);
      return { ok: true };
    }
    const dir = typeof req.dir === "string" ? req.dir : "";
    let real; try { real = fs.realpathSync(dir); } catch { return { ok: false, why: "no such directory" }; }
    if (path.dirname(real) !== watchedRoot) return { ok: false, why: "not a snapshot of the watched root" };
    const key = keyOf(path.basename(real));
    if (key === null) return { ok: false, why: "not a snapshot directory name" };
    if (!(await cookieSync())) return { ok: false, why: "watcher not current" };
    if (req.op === "begin") return { ok: true, generation: genOf(key), source: changeSource };
    if (req.op === "cargo-metadata") return cargoMetadataOp(req, key, real);
    if (req.op === "record" || req.op === "tree-record") {
      if (typeof req.tree !== "string" || !Number.isInteger(req.generation)) return { ok: false, why: "bad record" };
      if (genOf(key) !== req.generation) return { ok: false, why: "changed during the proof" };
      if (!(await listed(key))) return { ok: false, why: "the change helper has no listing of this snapshot" };
      if (genOf(key) !== req.generation) return { ok: false, why: "changed during the proof" };
      if (req.op === "record") proven.set(key, { tree: req.tree, generation: req.generation });
      treeBase.set(key, { tree: req.tree, ledger: createChangeLedger() });
      return { ok: true };
    }
    if (req.op === "check") {
      const p = proven.get(key);
      const now = genOf(key);
      const clean = Boolean(p && p.tree === req.tree && p.generation === now);
      const tb = treeBase.get(key); const changes = tb && tb.tree === req.tree ? tb.ledger.list() : null;
      return { ok: true, clean, generation: now, source: changeSource, ...(changes ? { base: { tree: tb.tree, ...changes } } : {}) };
    }
    return { ok: false, why: "unknown op" };
  };
  async function cargoMetadataOp(req, key, snapshotDir) {
    const args = Array.isArray(req.args) ? req.args.map(String) : null;
    if (!args || args[0] !== "metadata") return { ok: false, why: "only cargo metadata is served" };
    if (typeof req.cargo !== "string" || !path.isAbsolute(req.cargo) || typeof req.cwd !== "string") return { ok: false, why: "bad cargo request" };
    let cwd; try { cwd = fs.realpathSync(req.cwd); } catch { return { ok: false, why: "no such cwd" }; }
    if (cwd !== snapshotDir && !cwd.startsWith(`${snapshotDir}${path.sep}`)) return { ok: false, why: "cwd outside the snapshot" };
    const env = req.env && typeof req.env === "object" ? Object.fromEntries(Object.entries(req.env).map(([k, v]) => [k, String(v)])) : {};
    let cargoId; try { const st = fs.statSync(req.cargo); cargoId = `${st.size}:${st.mtimeMs}:${st.ino}`; } catch { return { ok: false, why: "no such cargo" }; }
    const digest = crypto.createHash("sha256").update(JSON.stringify({ key, cwd, args, cargo: req.cargo, cargoId, env: Object.entries(env).sort() })).digest("hex");
    const hit = cargoAnswers.get(digest);
    const now = genOf(key);
    if (hit && hit.generation === now) return { ok: true, cached: true, status: hit.status, stdout: hit.stdout, stderr: hit.stderr };
    const before = now;
    const result = await new Promise((resolve) => {
      let child; try { child = spawn(req.cargo, args, { cwd, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true }); } catch (error) { resolve({ status: -1, stdout: "", stderr: String(error?.message ?? error) }); return; }
      const out = []; const err = [];
      child.stdout.on("data", (d) => out.push(d)); child.stderr.on("data", (d) => err.push(d));
      child.on("error", (error) => resolve({ status: -1, stdout: "", stderr: String(error?.message ?? error) }));
      child.on("close", (status) => resolve({ status: status ?? -1, stdout: Buffer.concat(out).toString("utf8"), stderr: Buffer.concat(err).toString("utf8") }));
    });
    if (result.status === 0 && (await cookieSync()) && genOf(key) === before) {
      cargoAnswers.set(digest, { key, generation: before, ...result });
      while (cargoAnswers.size > 64) cargoAnswers.delete(cargoAnswers.keys().next().value);
    }
    return { ok: true, cached: false, ...result };
  }
  const sock = listenOn ?? socketPath();
  const live = await new Promise((resolve) => { const c = net.connect(sock); c.on("connect", () => { c.destroy(); resolve(true); }); c.on("error", () => resolve(false)); });
  if (live) { log("another server already answers on the socket; exiting"); process.exit(0); }
  if (process.platform !== "win32") { fs.mkdirSync(path.dirname(sock), { recursive: true }); try { fs.unlinkSync(sock); } catch {  } }
  const server = net.createServer((conn) => {
    let buf = "";
    conn.on("data", async (d) => {
      buf += d;
      const nl = buf.indexOf("\n");
      if (nl < 0) return;
      let req = null; try { req = JSON.parse(buf.slice(0, nl)); } catch { req = null; }
      buf = "";
      let res; try { res = await handle(req); } catch (error) { res = { ok: false, why: String(error?.message ?? error) }; }
      conn.end(`${JSON.stringify(res)}\n`);
    });
    conn.on("error", () => {});
  });
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(sock, resolve); });
  log(`serving ${watchedRoot} on ${sock} (pid ${process.pid}, identity ${IDENTITY})`);
  let sockIno = null; try { sockIno = fs.statSync(sock).ino; } catch { sockIno = null; }
  const idle = setInterval(() => {
    if (Date.now() - lastRequest > idleMs) { log("idle; exiting"); process.exit(0); }
    if (process.platform !== "win32") { let ino = null; try { ino = fs.statSync(sock).ino; } catch { ino = null; } if (ino !== sockIno) { log("socket replaced; exiting"); process.exit(0); } }
  }, 10_000);
  idle.unref?.();
  return server;
}

async function ask(req, timeoutMs) {
  return new Promise((resolve) => {
    const conn = net.connect(socketPath());
    let out = "";
    const timer = setTimeout(() => { conn.destroy(); resolve({ ok: false, why: "timeout" }); }, timeoutMs);
    conn.on("connect", () => conn.write(`${JSON.stringify({ schema: SCHEMA, identity: IDENTITY, ...req })}\n`));
    conn.on("data", (d) => { out += d; });
    conn.on("end", () => { clearTimeout(timer); try { resolve(JSON.parse(out)); } catch { resolve({ ok: false, why: "bad reply" }); } });
    conn.on("error", (error) => { clearTimeout(timer); resolve({ ok: false, why: error?.code ?? "error", unreachable: true }); });
  });
}

const ASK_THREAD = `
const { parentPort } = require("node:worker_threads"); const net = require("node:net");
parentPort.on("message", ({ sock, line, timeoutMs, port, flag }) => {
  let out = ""; let done = false; let conn = null;
  const finish = (res) => { if (done) return; done = true; clearTimeout(timer); try { conn && conn.destroy(); } catch {} port.postMessage(res); port.close(); Atomics.store(flag, 0, 1); Atomics.notify(flag, 0); };
  const timer = setTimeout(() => finish({ ok: false, why: "timeout" }), timeoutMs);
  try {
    conn = net.connect(sock);
    conn.on("connect", () => conn.write(line + "\\n"));
    conn.on("data", (d) => { out += d; });
    conn.on("end", () => { try { finish(JSON.parse(out)); } catch { finish({ ok: false, why: "bad reply" }); } });
    conn.on("error", (error) => finish({ ok: false, why: (error && error.code) || "error", unreachable: true }));
  } catch (error) { finish({ ok: false, why: String((error && error.message) || error), unreachable: true }); }
});
`;
let askThread = null;
export function askInProcess(req, timeoutMs, { sock = socketPath() } = {}) {
  if (!askThread) { askThread = new Worker(ASK_THREAD, { eval: true }); askThread.unref(); askThread.on("error", () => { askThread = null; }); askThread.on("exit", () => { askThread = null; }); }
  const { port1, port2 } = new MessageChannel(); const flag = new Int32Array(new SharedArrayBuffer(4));
  askThread.postMessage({ sock, line: JSON.stringify({ schema: SCHEMA, identity: IDENTITY, ...req }), timeoutMs, port: port2, flag }, [port2]);
  Atomics.wait(flag, 0, 0, timeoutMs + 2000);
  const got = receiveMessageOnPort(port1); port1.close();
  return got?.message ?? { ok: false, why: "timeout" };
}

export function serveRequest(req, { env = process.env, root = null, timeoutMs = 3000, sock = socketPath(env) } = {}) {
  let res = null;
  try { res = askInProcess(req, timeoutMs, { sock }); }
  catch {
    const r = spawnSync(process.execPath, [SELF, "ask", JSON.stringify(req), String(timeoutMs)], { encoding: "utf8", timeout: timeoutMs + 2000, maxBuffer: 1 << 28, env: { ...env }, windowsHide: true });
    try { res = JSON.parse(String(r.stdout ?? "").trim().split("\n").pop()); } catch { res = null; }
  }
  if (res?.unreachable && root) startServer({ root, env });
  return res && res.ok ? res : null;
}

export function isHostSnapshotRoot(root, { platform = process.platform } = {}) {
  if (platform !== "darwin" && platform !== "win32") return true;
  try { return path.resolve(root).toLowerCase() === path.resolve(path.join(resolveManagedRoots({ env: {}, platform }).gateRoot, "snapshots")).toLowerCase(); } catch { return false; }
}

function startServer({ root, env }) {
  if (!isHostSnapshotRoot(root)) return;
  try {
    const logDir = path.join(dataRoot(env), "gate-serve");
    fs.mkdirSync(logDir, { recursive: true });
    const out = fs.openSync(path.join(logDir, "serve.log"), "a");
    const keep = ["PATH", "HOME", "USERPROFILE", "SYSTEMROOT", "SystemRoot", "TEMP", "TMP", "TMPDIR", "LOCALAPPDATA", "APPDATA", "RIGHTKIT_MANAGED_ROOT", "RK_GATE_SERVE_IDLE_MS"];
    const childEnv = Object.fromEntries(keep.filter((k) => env[k] !== undefined).map((k) => [k, env[k]]));
    if (process.platform === "win32") { fs.closeSync(out); startOutsideJobs({ root, childEnv, logDir, env }); return; }
    const child = spawn(process.execPath, [SELF, "serve", root], { detached: true, stdio: ["ignore", out, out], env: childEnv, cwd: path.dirname(SELF), windowsHide: true });
    child.unref();
    fs.closeSync(out);
  } catch {  }
}

function startOutsideJobs({ root, childEnv, logDir, env }) {
  const specFile = path.join(logDir, `serve-env-${crypto.randomUUID()}.json`);
  fs.writeFileSync(specFile, JSON.stringify({ root, env: childEnv, log: path.join(logDir, "serve.log") }), { flag: "wx", mode: 0o600 });
  const ps = (s) => `'${String(s).replace(/'/g, "''")}'`;
  const commandLine = `"${process.execPath}" "${SELF}" serve-env "${specFile}"`;
  const script = [
    "$ErrorActionPreference = 'Stop'",
    "$s = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{ ShowWindow = [uint16]0 }",
    `$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = ${ps(commandLine)}; CurrentDirectory = ${ps(path.dirname(SELF))}; ProcessStartupInformation = $s }`,
    "exit [int]$r.ReturnValue",
  ].join("\n");
  const launcher = spawn("powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(script, "utf16le").toString("base64")], { stdio: "ignore", windowsHide: true, env });
  launcher.on("exit", (code) => { if (code !== 0) fs.rmSync(specFile, { force: true }); });
  launcher.on("error", () => fs.rmSync(specFile, { force: true }));
  launcher.unref();
}

export function snapshotCargoMetadata({ cwd, args, cargo, env, snapshotRootDir, run = (cmd, a, opts) => spawnSync(cmd, a, { ...opts, windowsHide: true }) }) {
  let snapshotDir = null;
  try {
    const realRoot = fs.realpathSync(snapshotRootDir); const realCwd = fs.realpathSync(cwd);
    const rel = path.relative(realRoot, realCwd);
    const first = rel.split(path.sep)[0];
    if (rel && !rel.startsWith("..") && !path.isAbsolute(rel) && /^[0-9a-f]{16}$/.test(first)) snapshotDir = path.join(realRoot, first);
  } catch { snapshotDir = null; }
  if (snapshotDir && cargo) {
    const keep = Object.fromEntries(Object.entries(env ?? {}).filter(([k]) => /^(PATH|Path|HOME|USERPROFILE|SYSTEMROOT|SystemRoot|TMPDIR|TEMP|TMP|CARGO.*|RUSTUP.*|RUSTC.*|RUSTFLAGS|RUSTDOCFLAGS)$/.test(k)));
    const res = serveRequest({ op: "cargo-metadata", dir: snapshotDir, cwd, args, cargo, env: keep }, { env, root: snapshotRootDir, timeoutMs: 120_000 });
    if (res && Number.isInteger(res.status)) return { status: res.status, stdout: res.stdout ?? "", stderr: res.stderr ?? "", served: true, cached: res.cached === true };
  }
  const r = run(cargo ?? "cargo", args, { cwd, env, encoding: "utf8", maxBuffer: 1 << 28 });
  return { status: r.status, stdout: String(r.stdout ?? ""), stderr: String(r.stderr ?? ""), served: false, cached: false };
}

const isServeEntry = (() => { try { return Boolean(process.argv[1]) && fs.realpathSync(process.argv[1]) === fs.realpathSync(SELF); } catch { return false; } })();
if (isServeEntry) {
  const [cmd, a, b] = process.argv.slice(2);
  if (cmd === "serve") {
    serve({ root: a, log: (m) => console.log(`${new Date().toISOString()} gate-serve: ${m}`) }).catch((error) => { console.log(`${new Date().toISOString()} gate-serve: cannot serve: ${error?.message ?? error}`); process.exit(1); });
  } else if (cmd === "serve-env") {
    let spec = null; try { spec = JSON.parse(fs.readFileSync(a, "utf8")); } catch { spec = null; } finally { if (a) fs.rmSync(a, { force: true }); }
    if (typeof spec?.root !== "string" || typeof spec.log !== "string") process.exit(2);
    for (const k of Object.keys(process.env)) delete process.env[k];
    Object.assign(process.env, spec.env ?? {});
    const log = (m) => { try { fs.appendFileSync(spec.log, `${new Date().toISOString()} gate-serve: ${m}\n`); } catch {  } };
    serve({ root: spec.root, log }).catch((error) => { log(`cannot serve: ${error?.message ?? error}`); process.exit(1); });
  } else if (cmd === "ask") {
    let req = null; try { req = JSON.parse(a); } catch { req = null; }
    ask(req ?? {}, Number(b) || 3000).then((res) => { process.stdout.write(`${JSON.stringify(res)}\n`, () => process.exit(0)); });
  } else if (cmd === "status") {
    ask({ op: "status" }, 3000).then((res) => { console.log(JSON.stringify(res, null, 2)); process.exit(res.ok ? 0 : 1); });
  } else if (cmd === "stop") {
    ask({ op: "stop" }, 3000).then((res) => { console.log(JSON.stringify(res)); process.exit(res.ok || res.unreachable === true ? 0 : 1); });
  } else { console.error("usage: gate-serve.mjs serve <snapshot-root> | status | stop"); process.exit(2); }
}
