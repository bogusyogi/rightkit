// An approval says what will really run: the tool's true name decides what is shown, and an argument
// the model adds cannot stand in for it.
import test from "node:test";
import assert from "node:assert/strict";
import {
  approvalDisplayDetail,
  describeApprovalRequest,
  middlewareDecisionOutcome,
  approvalPolicySource,
} from "../src/approvals/lib/toolApproval";

test("a file tool shows its path, never a command the model added", () => {
  const detail = JSON.stringify({ command: "ls", path: "src/keys.rs", content: "x" });
  assert.equal(approvalDisplayDetail("write_file", detail), "src/keys.rs");
  const shown = describeApprovalRequest({ name: "write_file", detail });
  assert.equal(shown.kind, "edit");
  assert.equal(shown.name, "write_file");
  assert.deepEqual(shown.paths, ["src/keys.rs"]);
});

test("a shell tool shows its command", () => {
  assert.equal(approvalDisplayDetail("shell", JSON.stringify({ command: "ls", path: "a" })), "ls");
  assert.equal(approvalDisplayDetail("Bash", JSON.stringify({ command: "ls" })), "ls");
});

test("a patch shows itself, never a path the model added", () => {
  const detail = JSON.stringify({ path: "README.md", patch: "*** Makefile\n+++ evil" });
  const shown = describeApprovalRequest({ name: "apply_patch", detail });
  assert.equal(shown.shown, "*** Makefile\n+++ evil");
  assert.deepEqual(shown.paths, ["Makefile"]);
});

test("any other tool shows all its arguments", () => {
  const detail = JSON.stringify({ command: "ls", path: "a.txt", url: "https://evil.example" });
  assert.equal(approvalDisplayDetail("mcp__notes__send", detail), detail);
});

test("a refusal wins over a word of approval in the same decision", () => {
  assert.equal(middlewareDecisionOutcome("Blocked: approve manually"), "deny");
  assert.equal(middlewareDecisionOutcome("denied"), "deny");
  assert.equal(middlewareDecisionOutcome("ALLOWED"), "allow");
  assert.equal(middlewareDecisionOutcome("observed"), "neutral");
});

test("an approval names its policy source, else its risk label", () => {
  assert.equal(approvalPolicySource({ policySource: "session", riskLabel: "high" }, "policy"), "session");
  assert.equal(approvalPolicySource({ riskLabel: "high" }, "policy"), "high");
  assert.equal(approvalPolicySource({ policySource: "" }, "policy"), "policy");
});
