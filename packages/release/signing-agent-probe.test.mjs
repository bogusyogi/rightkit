import "./test-support/real-home-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { executeSigningRequest, startSigningAgent } from "./rightkit-signing-agent.mjs";

// A probe has no timeoutMs. The queue must not add one before re-validating it (Prana, 18 December 2026:
// request.accepted then request.failed MAC_SIGNING_AGENT_PROTOCOL "Unknown request fields or invalid object").
test("a probe passes the agent's queue and reports keychain state instead of a protocol failure", { skip: process.platform !== "darwin" }, async () => {
  const directory = fs.mkdtempSync(path.join("/tmp", "rkp-"));
  fs.chmodSync(directory, 0o700);
  const paths = { directory, socket: path.join(directory, "s"), token: path.join(directory, "token"), config: path.join(directory, "config.json"), runtime: path.join(directory, "runtime"), log: path.join(directory, "log.jsonl") };
  fs.writeFileSync(paths.config, JSON.stringify({ schema: 1, home: directory, username: os.userInfo().username, pnpm: "/usr/bin/true", roots: [directory], environmentPath: "/usr/bin:/bin" }), { mode: 0o600 });
  const events = [];
  const run = (cmd, args) => ({ status: 0, stdout: /find-identity/.test(args.join(" ")) ? '  1) ABC "Developer ID Application: Test (XYZ)"\n     1 valid identities found\n' : "", stderr: "" });
  const server = await startSigningAgent({ paths, run, log: (e) => events.push(e) });
  try {
    const token = fs.readFileSync(paths.token, "utf8");
    const reply = await new Promise((resolve, reject) => {
      const socket = net.createConnection(paths.socket);
      let out = "";
      socket.on("data", (d) => { out += d; });
      socket.on("end", () => resolve(JSON.parse(out.trim().split("\n").at(-1))));
      socket.on("error", reject);
      socket.write(`${JSON.stringify({ schema: 1, token, type: "probe" })}\n`);
    });
    assert.notEqual(reply.code, "MAC_SIGNING_AGENT_PROTOCOL", JSON.stringify(reply));
    assert.equal(typeof reply.hasDeveloperId, "boolean", JSON.stringify(reply));
    assert.equal(typeof reply.keychainOk, "boolean", JSON.stringify(reply));
    assert.ok(events.some((e) => e.event === "request.completed" && e.type === "probe"), JSON.stringify(events));
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("the agent's default roots include the Go gate's home, so a gate package step can be signed", async () => {
  const { defaultSigningRoots } = await import("./rightkit-signing-agent.mjs");
  const home = "/Users/someone";
  const set = defaultSigningRoots(home, "/Volumes/D/.rightkit-managed", [], { GATE_HOME: "/Volumes/X/gate-home" });
  for (const root of ["/Volumes/X/gate-home", "/Volumes/D/RustRight/home", "/Users/someone/.simple-gate"]) assert.ok(set.includes(root), root);
  const unset = defaultSigningRoots(home, "/Volumes/D/.rightkit-managed", [], {});
  assert.ok(unset.includes("/Volumes/D/RustRight/home") && unset.includes("/Users/someone/.simple-gate"));
  assert.ok(!unset.some((r) => r === "" || r === "/"), JSON.stringify(unset));
});
test("GATE_HOME that is the filesystem root, the home, or a volume root is never a signing root", async () => {
  const { gateHomeRoots, defaultSigningRoots } = await import("./rightkit-signing-agent.mjs");
  const home = "/Users/someone";
  for (const bad of ["/", home, `${home}/`, "/Volumes", "/Volumes/D", "relative/gate", ""]) {
    const roots = gateHomeRoots(home, { GATE_HOME: bad });
    assert.ok(!roots.includes(path.resolve(bad || ".")) || bad === "", `${JSON.stringify(bad)} -> ${JSON.stringify(roots)}`);
    assert.deepEqual(roots, ["/Volumes/D/RustRight/home", "/Users/someone/.simple-gate"], JSON.stringify(bad));
    const set = defaultSigningRoots(home, "/Volumes/D/.rightkit-managed", [], { GATE_HOME: bad });
    for (const root of ["/", home, "/Volumes", "/Volumes/D"]) assert.ok(!set.includes(root), `${JSON.stringify(bad)} leaked ${root}`);
  }
  const dedicated = gateHomeRoots(home, { GATE_HOME: "/Volumes/D/RustRight/home" });
  assert.ok(dedicated.includes("/Volumes/D/RustRight/home"));
  assert.ok(gateHomeRoots(home, { GATE_HOME: "/Volumes/X/gate-home" }).includes("/Volumes/X/gate-home"));
});

// Prana, 19 December 2026: "Codesign failed (exit 1): ...pulse-hub: replacing existing signature", and nothing else. A
// codesign that was killed or never started has no exit status; the report must say so instead of a bare first line.
test("a codesign that is killed reports the signal, not only the stderr line it left", () => {
  const request = { schema: 1, type: "codesign", cwd: "/tmp", timeoutMs: 60000, items: [{ path: "/tmp/x", identity: "ABC", force: true }] };
  const run = () => ({ status: null, signal: "SIGKILL", stdout: "", stderr: "/tmp/x: replacing existing signature\n" });
  assert.throws(() => executeSigningRequest(request, { run, home: "/Users/test", environmentPath: "/usr/bin:/bin" }), (error) => {
    assert.match(error.message, /exit none; killed by SIGKILL/);
    assert.match(error.message, /replacing existing signature/);
    return true;
  });
  const spawnFailed = () => ({ status: null, error: Object.assign(new Error("spawn EACCES"), { code: "EACCES" }), stdout: "", stderr: "" });
  assert.throws(() => executeSigningRequest(request, { run: spawnFailed, home: "/Users/test", environmentPath: "/usr/bin:/bin" }), /spawn error: EACCES/);
  const plainFail = () => ({ status: 1, stdout: "", stderr: "/tmp/x: errSecInternalComponent\n" });
  assert.throws(() => executeSigningRequest(request, { run: plainFail, home: "/Users/test", environmentPath: "/usr/bin:/bin" }), /Codesign failed \(exit 1\): \/tmp\/x: errSecInternalComponent/);
});
