import test from "node:test";
import assert from "node:assert/strict";
import { classifyNetworkUnavailable, testResultsProblem, testScriptIsChecksOnly } from "./deterministic-scans.mjs";

const PULSE_TEST = "node scripts/comments/comments.mjs check && node scripts/lint/no-fake-data.mjs check && node scripts/check-protected-keys.mjs && node scripts/check-shared-names.mjs && node scripts/check-ffi-header.mjs";

test("a repo-checks test script is judged on its exit code", () => {
  assert.equal(testScriptIsChecksOnly({ test: PULSE_TEST }), true);
  assert.equal(testScriptIsChecksOnly({ test: "pnpm run checks", checks: "node scripts/a.mjs && node scripts/b.mjs" }), true);
  assert.equal(testResultsProblem({ runner: "checks", tests: 0, pass: 0, fail: 0 }), null);
});

test("anything that can be a test runner still needs a summary", () => {
  for (const test_ of ["vitest run", "node --test", "node --test src/", "jest --ci", "mocha", "node scripts/a.mjs && vitest", "playwright test",
    "node a.test.mjs", "pnpm run unit", "pnpm exec foo", "pnpm test", "rightkit-host-gate --to test", "tsx --test x.ts"]) {
    assert.equal(testScriptIsChecksOnly({ test: test_ }), false, test_);
  }
  assert.equal(testScriptIsChecksOnly({ test: "pnpm run a", a: "vitest run" }), false);
  assert.equal(testScriptIsChecksOnly({}), false);
  assert.equal(testScriptIsChecksOnly({ test: "pnpm run test" }), false);
  assert.equal(testResultsProblem(null).code, "NO_TEST_SUMMARY");
});

test("registry and DNS failures are not a verdict, a real audit finding is", () => {
  const dns = "ERR_PNPM_AUDIT_BAD_RESPONSE  The audit endpoint (at https://registry.npmjs.org/-/npm/v1/security/audits) responded with 500: No such host is known. (os error 11001)";
  assert.equal(classifyNetworkUnavailable(dns)?.code, "NETWORK_UNAVAILABLE");
  for (const t of ["getaddrinfo ENOTFOUND registry.npmjs.org", "read ECONNRESET", "connect ETIMEDOUT 104.16.0.1:443", "EAI_AGAIN registry"]) {
    assert.equal(classifyNetworkUnavailable(t)?.code, "NETWORK_UNAVAILABLE", t);
  }
  assert.equal(classifyNetworkUnavailable("3 vulnerabilities found\nSeverity: 1 moderate | 2 high"), null);
  assert.equal(classifyNetworkUnavailable("┌─────┬───┐\n│ high │ Prototype Pollution in foo │ GHSA-abcd-1234-wxyz\ngetaddrinfo ENOTFOUND x"), null);
  assert.equal(classifyNetworkUnavailable("ERR_PNPM_AUDIT_BAD_RESPONSE responded with 500: Internal Server Error")?.code, "NETWORK_UNAVAILABLE", "a registry error answer is no audit finding either");
  assert.equal(classifyNetworkUnavailable("ERR_PNPM_AUDIT_BAD_RESPONSE 3 vulnerabilities found\nSeverity: 3 high"), null, "a finding wins");
  assert.equal(classifyNetworkUnavailable(""), null);
});
