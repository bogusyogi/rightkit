import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { dispatchHookEvent, normalizeHookEvent } from "../lib/runtime.mjs";

const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const CLI_PATH = path.join(PACKAGE_ROOT, "bin", "rightkit-hooks.mjs");

test("normalizeHookEvent validates payload shape and required event", () => {
  for (const bad of [null, undefined, "string", 42, true, []]) {
    assert.throws(() => normalizeHookEvent(bad), {
      name: "TypeError",
      message: "HookHost payload must be an object",
    });
  }
  for (const missing of [{}, { event: "" }, { event: "   " }, { hook_event_name: 123 }]) {
    assert.throws(() => normalizeHookEvent(missing), {
      name: "TypeError",
      message: "HookHost event is required",
    });
  }
});

test("normalizeHookEvent resolves field alias precedence and freezes result and payload copy", () => {
  const input = {
    hook_event_name: "   ",
    hookEventName: "PreToolUse",
    event: "fallback",
    thread_id: "thread-1",
    session_id: "session-2",
    sessionId: "session-3",
    tool_name: "Read",
    toolName: "Write",
    tool_use_id: "tu-1",
    toolUseId: "tu-2",
    extra: "keep",
  };
  const normalized = normalizeHookEvent(input);
  assert.equal(normalized.schemaVersion, 1);
  assert.equal(normalized.event, "PreToolUse");
  assert.equal(normalized.sessionId, "thread-1");
  assert.equal(normalized.toolName, "Read");
  assert.equal(normalized.toolUseId, "tu-1");
  assert.equal(normalized.payload.extra, "keep");

  // Mutating caller input must not leak into normalized payload; returned objects are frozen.
  input.extra = "mutated";
  assert.equal(normalized.payload.extra, "keep");
  assert.equal(Object.isFrozen(normalized), true);
  assert.equal(Object.isFrozen(normalized.payload), true);

  // Absent optional fields normalize to null.
  const minimal = normalizeHookEvent({ event: "Stop" });
  assert.equal(minimal.sessionId, null);
  assert.equal(minimal.toolName, null);
  assert.equal(minimal.toolUseId, null);
});

test("dispatchHookEvent validates arguments and runs modules sequentially with frozen results", async () => {
  await assert.rejects(() => dispatchHookEvent({ event: "Stop" }, "not-an-array"), TypeError);
  for (const badTimeout of [0, -5, 1.5, Number.NaN, "100"]) {
    await assert.rejects(() => dispatchHookEvent({ event: "Stop" }, [], { timeoutMs: badTimeout }), {
      name: "TypeError",
      message: "HookHost timeout must be positive",
    });
  }
  await assert.rejects(() => dispatchHookEvent({ event: "Stop" }, [{ id: "bad" }]), {
    name: "TypeError",
    message: "HookHost modules require id and handle",
  });

  const order = [];
  const result = await dispatchHookEvent(
    { hook_event_name: "PostToolUse", tool_name: "Edit" },
    [
      {
        id: "first",
        async handle(event, { signal }) {
          order.push(`first:${event.toolName}:${signal.aborted}`);
          return { allow: true };
        },
      },
      {
        id: "second",
        handle() {
          order.push("second");
          return undefined;
        },
      },
    ],
  );

  assert.deepEqual(order, ["first:Edit:false", "second"]);
  assert.equal(result.schemaVersion, 1);
  assert.equal(result.event, "PostToolUse");
  assert.equal(result.status, "ok");
  assert.deepEqual(result.results, [
    { id: "first", status: "ok", output: { allow: true } },
    { id: "second", status: "ok", output: null },
  ]);
  assert.equal(Object.isFrozen(result), true);
  assert.equal(Object.isFrozen(result.results), true);
});

test("dispatchHookEvent isolates throwing modules and aborts timed-out modules", async () => {
  let aborted = false;
  const result = await dispatchHookEvent(
    { event: "PreToolUse" },
    [
      {
        id: "throws",
        handle() {
          throw new Error("boom");
        },
      },
      {
        id: "times-out",
        handle(_event, { signal }) {
          return new Promise(() => {
            signal.addEventListener("abort", () => {
              aborted = true;
            }, { once: true });
          });
        },
      },
      {
        id: "still-runs",
        handle() {
          return "after-failure";
        },
      },
    ],
    { timeoutMs: 40 },
  );

  assert.equal(aborted, true);
  assert.equal(result.status, "error");
  assert.deepEqual(result.results, [
    { id: "throws", status: "error", error: "boom" },
    { id: "times-out", status: "error", error: "HookHost module timed out: times-out" },
    { id: "still-runs", status: "ok", output: "after-failure" },
  ]);
});

test("rightkit-hooks CLI exit codes: 64 usage, 0 ok, 1 module error, 2 invalid JSON or stdin over 1 MiB", () => {
  const usage = spawnSync(process.execPath, [CLI_PATH], { encoding: "utf8", windowsHide: true });
  assert.equal(usage.status, 64);
  assert.match(usage.stderr, /usage: rightkit-hooks/);

  const tempDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-hooks-cli-")));
  try {
    const okMod = path.join(tempDir, "ok.mjs");
    const anonMod = path.join(tempDir, "anon.mjs");
    const failMod = path.join(tempDir, "fail.mjs");
    fs.writeFileSync(okMod, "export const id = 'ok-hook';\nexport function handleHook(ev) { return { seen: ev.event }; }\n");
    fs.writeFileSync(anonMod, "export function handleHook(ev) { return ev.sessionId; }\n");
    fs.writeFileSync(failMod, "export const id = 'fail-hook';\nexport function handleHook() { throw new Error('denied'); }\n");

    const ok = spawnSync(process.execPath, [CLI_PATH, okMod, anonMod], {
      input: JSON.stringify({ hook_event_name: "PreToolUse", session_id: "s-42" }),
      encoding: "utf8",
      windowsHide: true,
    });
    assert.equal(ok.status, 0, ok.stderr);
    const parsedOk = JSON.parse(ok.stdout);
    assert.equal(parsedOk.status, "ok");
    assert.deepEqual(parsedOk.results, [
      { id: "ok-hook", status: "ok", output: { seen: "PreToolUse" } },
      { id: anonMod, status: "ok", output: "s-42" },
    ]);

    const failed = spawnSync(process.execPath, [CLI_PATH, failMod], {
      input: JSON.stringify({ event: "PreToolUse" }),
      encoding: "utf8",
      windowsHide: true,
    });
    assert.equal(failed.status, 1, failed.stderr);
    const parsedFail = JSON.parse(failed.stdout);
    assert.equal(parsedFail.status, "error");
    assert.equal(parsedFail.results[0].error, "denied");

    const badJson = spawnSync(process.execPath, [CLI_PATH, okMod], {
      input: "{not json",
      encoding: "utf8",
      windowsHide: true,
    });
    assert.equal(badJson.status, 2);
    assert.match(badJson.stderr, /^RIGHTKIT_HOOKS_INVALID:/);

    const oversized = spawnSync(process.execPath, [CLI_PATH, okMod], {
      input: JSON.stringify({ event: "Stop", pad: "x".repeat(1024 * 1024 + 64) }),
      encoding: "utf8",
      windowsHide: true,
    });
    assert.equal(oversized.status, 2);
    assert.match(oversized.stderr, /RIGHTKIT_HOOKS_INVALID: HookHost stdin exceeds 1048576 bytes/);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});
