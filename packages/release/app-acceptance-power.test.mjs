import assert from "node:assert/strict";
import test from "node:test";
import { powerSourceNow, powerSourceOf } from "./app-acceptance-run.mjs";

test("the acceptance runner reads mains or battery from the host's own power report", () => {
  assert.equal(powerSourceOf("win32", "Online\r\n"), "ac");
  assert.equal(powerSourceOf("win32", "Offline\r\n"), "battery");
  assert.equal(powerSourceOf("win32", "Unknown\r\n"), "unknown");
  assert.equal(powerSourceOf("darwin", "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t100%; charged;"), "ac");
  assert.equal(powerSourceOf("darwin", "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t80%; discharging;"), "battery");
  assert.equal(powerSourceOf("darwin", ""), "unknown");
  assert.equal(powerSourceOf("linux", "anything"), "unknown");
});

test("a power probe that fails does not refuse the run", () => {
  const failing = () => { throw new Error("no powershell"); };
  assert.equal(powerSourceNow("win32", failing), "unknown");
  assert.equal(powerSourceNow("darwin", failing), "unknown");
  assert.equal(powerSourceNow("win32", () => "Offline\r\n"), "battery");
});
