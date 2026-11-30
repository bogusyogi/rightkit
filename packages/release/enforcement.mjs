// EN1-EN7: Class A no-fake-data / no-unapproved-unit-test scanner (Step 1C).
// Named EN* to avoid colliding with GATE-CONTRACT §6 E1-E21. Planted failing
// cases live in enforcement.test.mjs. Step 1 ships the scanner; per-app
// blocking of unmigrated commits activates at Step 3.
export const EN_RULES = Object.freeze([
  { id: "EN1", name: "no unapproved unit tests outside journey crates" },
  { id: "EN2", name: "exceptions only via the named exception file" },
  { id: "EN3", name: "no mock/fake/seed data" },
  { id: "EN4", name: "zero-hit literals" },
  { id: "EN5", name: "no unapproved switch inventory" },
  { id: "EN6", name: "journey crates: eyes/hands only, no eval/command" },
  { id: "EN7", name: "judge/acceptance files are not app-editable" },
]);
const FAKE = /\b(seed_|mock_|fake_|Mock|Fake|Stub|dummy[_ ]?data|fixture)/;
const ZERO_HIT = /remote-debugging-port|WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS/;
const SWITCH = /PULSE_QA_|RIGHTKIT_QA_|__RIGHTKIT_QA__|qa-native|test-mode/;
const JOURNEY_BAD = /\b(eval|command|invoke|seed|fixture)\b/;
const JUDGE = /(^|\/)(app-acceptance|acceptance-|judge|GATE-CONTRACT)/;
export function scanEnforcement(files = [], { journeyCrates = new Set(), approvedTests = new Set(), exceptionFile = "enforcement-exceptions.json" } = {}) {
  const fails = [];
  for (const f of files) {
    const p = String(f.path ?? ""), t = String(f.text ?? "");
    const isTest = /(\.test\.|\/tests?\/|#\[test\]|#\[cfg\(test\)\])/.test(p + "\n" + t);
    if (isTest && !approvedTests.has(p) && ![...journeyCrates].some((j) => p.includes(j))) fails.push({ id: "EN1", path: p, detail: "unapproved unit test outside journey crates" });
    if (FAKE.test(t) && !p.endsWith(exceptionFile)) fails.push({ id: "EN3", path: p, detail: "mock/fake/seed data" });
    if (ZERO_HIT.test(t)) fails.push({ id: "EN4", path: p, detail: "zero-hit literal" });
    if (SWITCH.test(t) && /src|app/.test(p)) fails.push({ id: "EN5", path: p, detail: "unapproved QA/test switch" });
    if ([...journeyCrates].some((j) => p.includes(j)) && JOURNEY_BAD.test(t)) fails.push({ id: "EN6", path: p, detail: "journey crate uses eval/command/fixture" });
    if (JUDGE.test(p) && f.appOwned) fails.push({ id: "EN7", path: p, detail: "app edits judge file" });
  }
  // EN2: any EN exception must be declared in the exception file itself.
  for (const f of files) if (/EN-EXCEPTION/.test(String(f.text ?? "")) && !String(f.path).endsWith(exceptionFile)) fails.push({ id: "EN2", path: f.path, detail: "exception outside exception file" });
  return fails;
}
