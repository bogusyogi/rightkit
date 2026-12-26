// The optional Linux broker route (Adrian, 2026-10-31: Linux normally needs no broker, but a broker is allowed on Linux). Real files and a real unix
// socket on disk judge the declared route; nothing here is a broker, an executor or a platform spoof: `spawn` only records what managed-cargo would
// have launched, which is how every managed-cargo test observes a launch.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { brokerManagedHost } from "./cargo-contract.mjs";
import {
  LINUX_BROKER_CLIENT_ENV, LINUX_BROKER_CLIENT_SHA256_ENV, LINUX_BROKER_REFUSAL, LINUX_BROKER_SOCKET_ENV,
  directHost, linuxBrokerDeclared, managedHost, resolveLinuxBrokerRoute, runCargoAsync, runCargoSync,
  NO_BROKER_ENV,
  gateNoBroker,
  isGateCargoWrapper,
  realCargoOf,
} from "./managed-cargo.mjs";
import { installCargoShim } from "./cargo-target-shim.mjs";

/** Unix socket paths are limited to 103 bytes on macOS and a hosted runner's hermetic temp root leaves no room: a socket's directory falls back to /tmp when the socket's path would not fit under the temp directory. */
const socketBase = (prefix, file) => (process.platform === "win32" || Buffer.byteLength(path.join(os.tmpdir(), `${prefix}XXXXXX`, file)) < 100 ? os.tmpdir() : "/tmp");
const BODY = "#!/bin/sh\nexit 0\n";
const sha = (body) => createHash("sha256").update(body).digest("hex");

/** Windows cannot hold the declared Linux broker route's endpoint: a unix socket file on a POSIX path (the route is Linux's only, and its judging reads POSIX paths). */
const NO_UNIX_SOCKET = process.platform === "win32" && "a declared Linux broker names a unix socket file on a POSIX path, which Windows cannot hold";
/** A real installed-looking tree under the temp directory: an executable client file and a listening unix socket. */
async function installed(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(socketBase("rk-linux-broker-", "broker.sock"), "rk-linux-broker-")));
  const server = net.createServer();
  const socket = path.join(dir, "broker.sock");
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(socket, resolve); });
  t.after(() => { server.close(); fs.rmSync(dir, { recursive: true, force: true }); });
  const client = path.join(dir, "rustright");
  fs.writeFileSync(client, BODY); fs.chmodSync(client, 0o755);
  return { dir, client, socket, env: { PATH: "/usr/bin", [LINUX_BROKER_CLIENT_ENV]: client, [LINUX_BROKER_SOCKET_ENV]: socket, [LINUX_BROKER_CLIENT_SHA256_ENV]: sha(BODY) } };
}

test("a Linux host with no declaration stays direct, whatever is on PATH or in the older broker variables", () => {
  const env = { PATH: "/home/u/.rightkit-managed/agent-bin:/usr/bin", RUSTRIGHT_BUILD_BROKER_SOCKET: "/run/rustright.sock", RIGHTKIT_BUILD_BROKER_SOCKET: "/run/rightkit.sock" };
  assert.equal(linuxBrokerDeclared(env, "linux"), false);
  assert.deepEqual(resolveLinuxBrokerRoute({ env, platform: "linux" }), { declared: false });
  assert.equal(directHost("linux", env), true);
  assert.equal(managedHost(env, "linux"), false);
  assert.equal(brokerManagedHost(env, "linux", () => true), false);
  const calls = [];
  runCargoSync(["metadata"], { env }, { platform: "linux", exists: () => false, spawn: (c, a) => { calls.push([c, ...a]); return { status: 0, stdout: "", stderr: "" }; } });
  assert.deepEqual(calls, [["cargo", "metadata"]], "unconfigured Linux runs cargo directly");
});

test("the declaration is Linux's only: Mac and Windows ignore it and keep their own broker routing", () => {
  const env = { [LINUX_BROKER_CLIENT_ENV]: "/x/rustright", [LINUX_BROKER_SOCKET_ENV]: "/x/b.sock" };
  assert.equal(linuxBrokerDeclared(env, "darwin"), false);
  assert.equal(linuxBrokerDeclared(env, "win32"), false);
  assert.deepEqual(resolveLinuxBrokerRoute({ env, platform: "darwin" }), { declared: false });
});

test("a declared route with a real client and a real listening socket validates, and reports the client's identity", { skip: NO_UNIX_SOCKET }, async (t) => {
  const host = await installed(t);
  const route = resolveLinuxBrokerRoute({ env: host.env, platform: "linux" });
  assert.deepEqual({ ...route }, { declared: true, ok: true, client: host.client, socket: host.socket, clientSha256: sha(BODY) });
  assert.equal(directHost("linux", host.env), false);
  assert.equal(managedHost(host.env, "linux"), true);
  assert.equal(brokerManagedHost(host.env, "linux", () => false), true);
  const pinned = resolveLinuxBrokerRoute({ env: { ...host.env, [LINUX_BROKER_CLIENT_SHA256_ENV]: sha(BODY).toUpperCase() }, platform: "linux" });
  assert.equal(pinned.ok, true, "a matching pin (either case) is accepted");
  for (const missing of [undefined, ""]) {
    const r = resolveLinuxBrokerRoute({ env: { ...host.env, [LINUX_BROKER_CLIENT_SHA256_ENV]: missing }, platform: "linux" });
    assert.deepEqual([r.declared, r.ok, r.code], [true, false, LINUX_BROKER_REFUSAL], "the pin is required");
    assert.match(r.problem, /CLIENT_SHA256 is not set/);
  }
});

test("every way a declared route can be wrong refuses with RK_LINUX_BROKER_UNAVAILABLE, naming the cause", { skip: NO_UNIX_SOCKET }, async (t) => {
  const host = await installed(t);
  const refused = (env, pattern, label) => {
    const r = resolveLinuxBrokerRoute({ env: { ...host.env, ...env }, platform: "linux" });
    assert.equal(r.declared, true, label); assert.equal(r.ok, false, label); assert.equal(r.code, LINUX_BROKER_REFUSAL, label);
    assert.match(r.problem, pattern, label);
  };
  refused({ [LINUX_BROKER_CLIENT_ENV]: undefined }, /LINUX_BROKER_CLIENT is (?:not set|empty)/, "client missing");
  const half = { PATH: "/usr/bin", [LINUX_BROKER_CLIENT_ENV]: host.client };
  assert.equal(resolveLinuxBrokerRoute({ env: half, platform: "linux" }).ok, false, "a half declaration refuses");
  refused({ [LINUX_BROKER_SOCKET_ENV]: "" }, /empty/, "socket empty");
  refused({ [LINUX_BROKER_CLIENT_ENV]: "rustright" }, /absolute path/, "relative client");
  refused({ [LINUX_BROKER_CLIENT_ENV]: `${host.dir}/../${path.basename(host.dir)}/rustright` }, /no '\.\.'/, "dot-dot client");
  refused({ [LINUX_BROKER_CLIENT_ENV]: path.join(host.dir, "absent") }, /cannot be resolved/, "client absent");
  refused({ [LINUX_BROKER_CLIENT_ENV]: host.dir }, /not a regular file/, "client is a directory");
  refused({ [LINUX_BROKER_SOCKET_ENV]: path.join(host.dir, "no-such.sock") }, /broker is not running here/, "no broker endpoint");
  refused({ [LINUX_BROKER_SOCKET_ENV]: host.client }, /not a unix socket/, "endpoint is a file");
  refused({ [LINUX_BROKER_CLIENT_SHA256_ENV]: "abc" }, /not a SHA-256/, "malformed pin");
  refused({ [LINUX_BROKER_CLIENT_SHA256_ENV]: sha("another client") }, /not the pinned/, "pin mismatch");
  refused({ RUSTRIGHT_BUILD_BROKER_SOCKET: "/elsewhere.sock" }, /ambiguous/, "another endpoint named");
  assert.equal(resolveLinuxBrokerRoute({ env: { ...host.env, RUSTRIGHT_BUILD_BROKER_SOCKET: host.socket }, platform: "linux" }).ok, true, "the same endpoint named twice is not a conflict");
  fs.chmodSync(host.client, 0o644);
  refused({}, /not executable/, "client not executable");
  fs.chmodSync(host.client, 0o775);
  refused({}, /group- or world-writable/, "client writable by its group");
  fs.chmodSync(host.client, 0o755);
  fs.chmodSync(host.dir, 0o777);
  refused({}, /group- or world-writable/, "a world-writable directory holds the client");
});

test("a declared route that refuses never runs cargo direct; a validated one launches the declared client at the declared endpoint", { skip: NO_UNIX_SOCKET }, async (t) => {
  const host = await installed(t);
  const calls = [];
  const unpinned = { ...host.env }; delete unpinned[LINUX_BROKER_CLIENT_SHA256_ENV];
  const spawn = (c, a, o) => { calls.push({ call: [c, ...a], socket: o?.env?.RUSTRIGHT_BUILD_BROKER_SOCKET }); return { status: 0, stdout: "", stderr: "" }; };
  // Valid: the client, never `cargo`, and the endpoint rides the child's environment.
  const ok = runCargoSync(["build", "-p", "a"], { env: host.env }, { platform: "linux", exists: () => false, spawn });
  assert.equal(ok.status, 0);
  assert.deepEqual(calls, [{ call: [host.client, "cargo", "build", "-p", "a"], socket: host.socket }]);
  // Invalid (the broker is stopped: its socket is gone): refused, zero launches, and the async twin refuses the same way.
  calls.length = 0;
  const gone = { ...host.env, [LINUX_BROKER_SOCKET_ENV]: path.join(host.dir, "stopped.sock") };
  const sync = runCargoSync(["build"], { env: gone }, { platform: "linux", exists: () => true, spawn });
  assert.equal(sync.status, null); assert.equal(sync.error.code, "RK_BROKER_UNAVAILABLE"); assert.match(sync.stderr, /RK_LINUX_BROKER_UNAVAILABLE/);
  const async_ = await runCargoAsync(["build"], { env: gone }, { platform: "linux", exists: () => true, spawn, spawnAsync: async (c, a) => { calls.push({ call: [c, ...a] }); return { status: 0, stdout: "", stderr: "" }; } });
  assert.equal(async_.error.code, "RK_BROKER_UNAVAILABLE");
  assert.deepEqual(calls, [], "no direct cargo, no client launch, with the declared broker unavailable");
  const unpinnedRun = runCargoSync(["build"], { env: unpinned }, { platform: "linux", exists: () => false, spawn });
  assert.equal(unpinnedRun.error.code, "RK_BROKER_UNAVAILABLE"); assert.match(unpinnedRun.stderr, /CLIENT_SHA256 is not set/);
  assert.deepEqual(calls, [], "a declaration without the client's pinned digest launches nothing");
});

test("a launched client's own unavailable answer is reported as the broker being unavailable on a declared Linux route", { skip: NO_UNIX_SOCKET }, async (t) => {
  const host = await installed(t);
  const spawn = () => ({ status: 1, stdout: "", stderr: "RK_BROKER_UNAVAILABLE: connect refused" });
  const r = runCargoSync(["check"], { env: host.env }, { platform: "linux", exists: () => false, spawn });
  assert.equal(r.error.code, "RK_BROKER_UNAVAILABLE");
});

test("data: inside a gate run outside the broker by exception, cargo runs direct on the Mac and Windows, never through the installed client", () => {
  for (const platform of ["darwin", "win32"]) {
    const calls = [];
    const env = { [NO_BROKER_ENV]: "adrian-2026-10-31-hr-blockers", RK_GATE_RUN: "run-1", PATH: "/usr/bin", HOME: "/Users/x" };
    runCargoSync(["metadata", "--no-deps"], { env }, { platform, exists: () => true, spawn: (c, a) => { calls.push([c, ...a]); return { status: 0, stdout: "", stderr: "" }; } });
    assert.deepEqual(calls, [["cargo", "metadata", "--no-deps"]], `${platform}: the real cargo, not the installed rustright client`);
  }
});

test("data: the no-broker marker means nothing outside a live gate run", () => {
  assert.equal(gateNoBroker({ [NO_BROKER_ENV]: "x" }), false, "no RK_GATE_RUN: not a door run");
  assert.equal(gateNoBroker({ RK_GATE_RUN: "run-1" }), false, "a door run with no exception keeps the broker");
  assert.equal(gateNoBroker({ [NO_BROKER_ENV]: "x", RK_GATE_RUN: "run-1" }), true);
  const calls = [];
  runCargoSync(["check"], { env: { [NO_BROKER_ENV]: "x", HOME: "/Users/x" } }, { platform: "darwin", exists: () => true, spawn: (c, a) => { calls.push([c, ...a]); return { status: 0, stdout: "", stderr: "" }; } });
  assert.notEqual(calls[0]?.[0], "cargo", "outside a door run the Mac keeps the installed client route");
});

test("a gate run under the no-broker exception is never a broker-managed host, so nothing drops the target the gate pinned", () => {
  const env = { RUSTRIGHT_BUILD_BROKER_SOCKET: "/tmp/rr.sock", RK_GATE_RUN: "1", RIGHTKIT_GATE_NO_BROKER: "adrian-2026-10-31-hr-blockers" };
  for (const platform of ["darwin", "win32"]) {
    assert.equal(brokerManagedHost({ ...env, RIGHTKIT_GATE_NO_BROKER: undefined }, platform, () => false), true, `${platform}: a broker socket alone is broker-managed`);
    assert.equal(brokerManagedHost(env, platform, () => true), false, `${platform}: the exception runs Cargo directly`);
  }
});

test("the cargo a gate wraps skips an outer gate's runtime wrapper on PATH and takes the next toolchain cargo (0.6.18 Linux qualify)", { skip: process.platform === "win32" }, () => {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "rk-real-cargo-"));
  try {
    const snap = path.join(base, "snap");
    fs.mkdirSync(snap);
    const toolchain = path.join(base, "toolchain", "cargo");
    fs.mkdirSync(path.dirname(toolchain));
    fs.writeFileSync(toolchain, BODY, { mode: 0o755 });
    const outer = installCargoShim({ base, snapshotRoot: snap, targetDirs: {}, realCargo: toolchain });
    assert.equal(isGateCargoWrapper(outer.shim), true, "installCargoShim's own script is recognised");
    assert.equal(isGateCargoWrapper(toolchain), false, "a toolchain cargo is not a wrapper");
    assert.equal(realCargoOf([outer.shim, toolchain]), toolchain, "the outer wrapper first on PATH is skipped");
    assert.equal(realCargoOf([toolchain, outer.shim]), toolchain);
    assert.equal(realCargoOf([outer.shim]), toolchain, "a lookup that names only the wrapper: the toolchain cargo its map records");
    assert.equal(realCargoOf([outer.shim], undefined, () => ({ realCargo: outer.shim })), undefined, "a map that names a wrapper names no cargo");
    assert.equal(realCargoOf([outer.shim], undefined, () => { throw new Error("gone"); }), undefined, "an unreadable map names no cargo");
    assert.equal(realCargoOf(["cargo", toolchain]), toolchain, "a relative entry is never taken");
  } finally { fs.rmSync(base, { recursive: true, force: true }); }
});

test("only the gate's own executor takes an outer gate's cargo wrapper off PATH; build-launch's executor keeps it (Oracle on f6f708277)", { skip: process.platform === "win32" }, async () => {
  const { resolveExecutor } = await import("./gate-executor.mjs");
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "rk-exec-wrap-"));
  try {
    const snap = path.join(base, "snap"); fs.mkdirSync(snap);
    const toolchainDir = path.join(base, "toolchain"); fs.mkdirSync(toolchainDir);
    fs.writeFileSync(path.join(toolchainDir, "cargo"), BODY, { mode: 0o755 });
    const outer = installCargoShim({ base, snapshotRoot: snap, targetDirs: {}, realCargo: path.join(toolchainDir, "cargo") });
    const env = { PATH: `${outer.bin}:${toolchainDir}` };
    const gate = resolveExecutor({ env, platform: "linux", gateWrappers: true });
    assert.equal(gate.env?.PATH, toolchainDir, "the gate's executor drops the outer wrapper");
    const child = resolveExecutor({ env, platform: "linux" });
    assert.equal(child.env, undefined, "a child's executor (build-launch) keeps the wrapper first on PATH");
  } finally { fs.rmSync(base, { recursive: true, force: true }); }
});

test("P071: a lock write other than the pin updater's exact update does not run cargo directly", () => {
  const env = { HOME: "/Users/x" };
  const calls = [];
  const spawn = (command) => { calls.push(command); return { status: 0, stdout: "", stderr: "" }; };
  const result = runCargoSync(["generate-lockfile"], { env }, { platform: "darwin", exists: () => false, spawn });
  assert.equal(result.error.code, "RK_BROKER_UNAVAILABLE");
  assert.deepEqual(calls, []);
});
