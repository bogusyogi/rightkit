import { test, beforeEach, after } from "node:test";
import assert from "node:assert/strict";
import {
  parseRemoteCandidates,
  remoteDeviceRename,
  remoteHostInvoke,
  remoteHostPair,
  remotePairingBegin,
  remoteRelativeTime,
  remoteStatus,
  shortRemoteFingerprint,
} from "@rightkit/agent-ui-core/lib/remote/remoteClient";

const calls = [];
globalThis.window = {
  __TAURI_INTERNALS__: {
    invoke: async (command, args) => {
      calls.push([command, args]);
      return { command };
    },
  },
};
beforeEach(() => (calls.length = 0));
after(() => {
  delete globalThis.window;
});

test("remote status is read with a payload-free command", async () => {
  assert.deepEqual(await remoteStatus(), { command: "remote_status" });
  assert.deepEqual(calls, [["remote_status", {}]]);
});

test("pairing starts with the one-time code command", async () => {
  await remotePairingBegin();
  assert.deepEqual(calls, [["remote_pairing_begin", {}]]);
});

test("a device rename sends the id and name", async () => {
  await remoteDeviceRename("dev-1", "Spare phone");
  assert.deepEqual(calls, [["remote_device_rename", { id: "dev-1", name: "Spare phone" }]]);
});

test("host pairing and host commands reach the native commands with their payloads", async () => {
  const pair = { host: "box.local:48213", fingerprint: "f".repeat(64), code: "12345678", candidates: ["192.168.1.10:48213"] };
  await remoteHostPair(pair);
  await remoteHostInvoke("remote:fp", "git_status", { path: "/repo" });
  assert.deepEqual(calls, [
    ["remote_host_pair", pair],
    ["remote_host_invoke", { id: "remote:fp", cmd: "git_status", args: { path: "/repo" } }],
  ]);
});

test("candidates are split and deduplicated, fingerprints and ages shortened", () => {
  assert.deepEqual(parseRemoteCandidates("box.local:1, 192.168.1.10:1\nbox.local:1"), ["box.local:1", "192.168.1.10:1"]);
  assert.equal(shortRemoteFingerprint("abcdef0123456789deadbeef"), "abcdef01\u2026deadbeef");
  assert.equal(remoteRelativeTime(0, 0), "just now");
  assert.equal(remoteRelativeTime(0, 60_000), "1m ago");
});
