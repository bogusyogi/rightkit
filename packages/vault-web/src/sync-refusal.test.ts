// The refusal a sync pass names. The two roster-backed refusals always; `auth` only when the server refused. Everything
// else, including a missing or non-string code, is no refusal.
import { test } from "node:test";
import assert from "node:assert/strict";
import { syncRefusal } from "./types.js";

const of = (status: Record<string, unknown>, serverRefused: boolean) => syncRefusal({ status, serverRefused });

test("names the two roster refusals from the status code", () => {
  for (const refused of [false, true]) {
    assert.equal(of({ code: "self_revoked", state: "halted" }, refused), "self_revoked");
    assert.equal(of({ code: "server_contradicts_roster", state: "halted" }, refused), "server_contradicts_roster");
  }
});

test("an auth status is a refusal only when the server refused", () => {
  assert.equal(of({ code: "auth", state: "error" }, true), "auth");
  assert.equal(of({ code: "auth", state: "error" }, false), undefined);
});

test("names no refusal for an ordinary status, a different code or no code", () => {
  for (const status of [{ code: "ok", state: "idle" }, { code: "rollback", state: "halted" }, { state: "idle" }, {}]) {
    assert.equal(of(status, false), undefined);
    assert.equal(of(status, true), undefined);
  }
});

test("refuses a code that is not a string, even when it spells a refusal", () => {
  assert.equal(of({ code: ["self_revoked"] }, true), undefined);
  assert.equal(of({ code: { toString: () => "self_revoked" } }, true), undefined);
});
