import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { coreSandboxStatus } from "@rightkit/agent-ui-settings/components/settings/tabs/execution/drafts";
import { provenanceSourceUrl } from "@rightkit/agent-ui-settings/components/settings/tabs/skills/skillViews";

test("the sandbox panel reads the core_sandbox diagnostics check", () => {
  const checks = [{ id: "other", status: "block" }, { id: "core_sandbox", status: "pass" }];
  assert.deepEqual(coreSandboxStatus({ checks }), { check: checks[1], status: "pass", fixStatus: "pass" });
  assert.deepEqual(coreSandboxStatus(null), { check: undefined, status: "warn", fixStatus: "pass" });
});

test("a skill review shows its normalised source URL, else the URL as given", () => {
  assert.equal(provenanceSourceUrl({ normalizedSourceUrl: "https://a", sourceUrl: "https://b" }), "https://a");
  assert.equal(provenanceSourceUrl({ normalizedSourceUrl: null, sourceUrl: "https://b" }), "https://b");
});

const readsReadinessBehindItsSwitch = (hook) => {
  const imported = hook.match(/import \{([^}]*)\} from "@rightkit\/agent-ui-core\/lib\/daemon";/)?.[1] ?? "";
  assert.match(imported, /\bgetReadiness\b/);
  assert.match(imported, /\bENABLE_READINESS_PANEL\b/);
  assert.match(hook, /\bgetReadiness\(/);
};

test("the readiness hook reads readiness through the daemon client, behind its switch", () => {
  readsReadinessBehindItsSwitch(fs.readFileSync(new URL("../src/hooks/useReadinessSnapshot.ts", import.meta.url), "utf8"));
});

test("a readiness hook without the switch, or that never reads, fails that rule", () => {
  const from = 'from "@rightkit/agent-ui-core/lib/daemon";';
  assert.throws(() => readsReadinessBehindItsSwitch(`import { getReadiness } ${from}\ngetReadiness(config);`), assert.AssertionError);
  assert.throws(() => readsReadinessBehindItsSwitch(`import { ENABLE_READINESS_PANEL, getReadiness } ${from}`), assert.AssertionError);
});
