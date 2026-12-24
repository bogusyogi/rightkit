import { test } from "node:test";
import assert from "node:assert/strict";
import { canRevokeAgent } from "./agents.js";
import { approvalLifetime, spanText, timeLeftText } from "./approvals.js";
import {
  attachmentSizeKb, collectionName, fieldInputMode, fieldInputType, fieldLabel, itemSubtitle, recordTypeOptions, shortId, spacedCode,
} from "./display.js";
import { joinNeedsAccount } from "./joinController.js";

const words = {
  expired: "expired",
  leftIn: (span: string) => `${span} left`,
  spanHours: (n: number) => `${n}h`,
  spanMinutes: (n: number) => `${n}m`,
  spanSeconds: (n: number) => `${n}s`,
};

test("time spans and the time left", () => {
  assert.deepEqual([spanText(3600, words), spanText(900, words), spanText(10, words)], ["1h", "15m", "1m"]);
  assert.deepEqual(
    [timeLeftText(100, 100_000, words), timeLeftText(189, 100_000, words), timeLeftText(190, 100_000, words)],
    ["expired", "89s left", "2m left"],
  );
});

test("how long an approval lasts", () => {
  const exact = { operation: "connector_call", once: { complete: true }, expires_at: 9 };
  assert.deepEqual(approvalLifetime(exact), { kind: "window", seconds: 600 });
  assert.deepEqual(approvalLifetime({ operation: "ssh_sign", expires_at: 9 }), { kind: "until_expiry", expiresAt: 9 });
  assert.deepEqual(approvalLifetime({ operation: "connector_call", expires_at: 9, duration_seconds: 0 }), { kind: "asked", seconds: undefined });
});

test("names, inputs and record types", () => {
  assert.equal(fieldLabel("card_number", {}), "Card number");
  assert.equal(collectionName([{ id: "a", name: "Home" }], "b"), "b");
  assert.deepEqual([fieldInputType("phone"), fieldInputType("number"), fieldInputMode("number")], ["tel", "text", "numeric"]);
  assert.deepEqual(recordTypeOptions([{ id: "bank_card" }], "old_type", {}, "None"), [
    { value: "bank_card", label: "bank card" },
    { value: "old_type", label: "old type" },
  ]);
  assert.deepEqual(recordTypeOptions([], "", {}, "None"), [{ value: "", label: "None" }]);
});

test("ids, codes, subtitles, sizes and the small rules", () => {
  assert.equal(shortId("0123456789"), "01234567…");
  assert.equal(spacedCode("123"), "1 2 3");
  assert.equal(itemSubtitle({ kind: "login", username: "" }, {}), "");
  assert.equal(itemSubtitle({ kind: "login", username: null }, { login: "Logins" }), "Logins");
  assert.deepEqual([attachmentSizeKb(0), attachmentSizeKb(1025)], [1, 2]);
  assert.deepEqual([canRevokeAgent({ status: "active" }), canRevokeAgent({ status: "revoked" })], [true, false]);
  assert.deepEqual([joinNeedsAccount("  "), joinNeedsAccount("x")], [true, false]);
});
