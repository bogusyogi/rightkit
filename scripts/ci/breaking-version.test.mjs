import assert from "node:assert/strict";
import test from "node:test";
import { breakingEntries, breakingVersionProblems, compatibleBump, saysBreaking } from "./breaking-version.mjs";

const unit = (version, changelog, name = "rightkit-x") => ({ name, version, file: `crates/${name}/CHANGELOG.md`, changelog });
const problems = (version, changelog, last = "0.3.7") => breakingVersionProblems({ units: [unit(version, changelog)], published: last ? { "rightkit-x": last } : {} });

test("a caret requirement decides what counts as compatible", () => {
  for (const [from, to, same] of [["0.3.7", "0.3.8", true], ["0.3.7", "0.4.0", false], ["1.2.0", "1.9.0", true], ["1.2.0", "2.0.0", false], ["0.0.1", "0.0.2", false], ["0.6.118", "0.6.120-rc.37", true], ["0.9.0", "1.0.0", false]]) {
    assert.equal(compatibleBump(from, to), same, `${from} -> ${to}`);
  }
});

test("a breaking entry under a patch number is refused, and a big enough number passes", () => {
  const log = (v) => `# Changelog\n\n## ${v} (unpublished)\n\n- Added: a.\n- **Breaking:** \`b\` is gone.\n\n## 0.3.7\n\n- First.\n`;
  const [problem, ...rest] = problems("0.3.8", log("0.3.8"));
  assert.equal(rest.length, 0);
  assert.match(problem.problem, /^crates\/rightkit-x\/CHANGELOG\.md:6: rightkit-x 0\.3\.8 says Breaking \(1 entry since the published 0\.3\.7\)/);
  assert.match(problem.fix, /raise rightkit-x to 0\.4\.0/);
  assert.deepEqual(problems("0.4.0", log("0.4.0")), []);
  assert.match(problems("1.3.0", "## 1.3.0\n- Breaking: x\n", "1.2.0")[0].fix, /to 2\.0\.0/);
});

test("an older unpublished section counts, a published one does not", () => {
  assert.equal(problems("0.3.9", "## 0.3.9\n- Pins y.\n\n## 0.3.8\n- BREAKING for constructors: z.\n\n## 0.3.7\n").length, 1);
  assert.equal(problems("0.3.8", "## 0.3.8\n- Fix.\n\n## 0.3.7\n- **Breaking:** old.\n").length, 0);
  assert.equal(problems("0.3.8", "## Unreleased\n- Breaking: q.\n\n## 0.3.7\n").length, 1);
});

test("a package that was never published has no dependent to break", () => {
  assert.deepEqual(problems("0.1.0", "## 0.1.0\n- Breaking: x.\n", null), []);
});

test("every way the changelogs mark a break is read, and prose about breaking is not", () => {
  for (const line of ["- **Breaking:** x", "- BREAKING: x", "- BREAKING for Rust constructors: x", "- **Breaking for installed data:** x", "- breaking: x", "### Breaking", "### Breaking changes", "Breaking: x", "**Breaking** x", "## 0.4.1 (Breaking: x)", "- Changed (BREAKING): x"]) assert.equal(saysBreaking(line), true, line);
  for (const line of ["- Retries stop after a circuit breaking twice.", "  breaking the loop early.", "- Not breaking: x", "- Non-breaking: x", "- NON-BREAKING: x", "- Breaking changes: none.", "- A semver-breaking dependency.", "- Line breaking in captions is fixed."]) assert.equal(saysBreaking(line), false, line);
});

test("code fences are not entries", () => {
  assert.deepEqual(breakingEntries("## 0.3.8\n```\n- Breaking: sample\n```\n- Fix.\n", "0.3.7"), []);
});

test("a complete entry copied verbatim from the current release is already accounted for", () => {
  const entry = "- BREAKING, removed: the old constructor.";
  const log = (above, below = entry, heading = "0.3.7") =>
    `## Unreleased\n\n${above}\n\n## ${heading}\n\n${below}\n`;
  assert.deepEqual(problems("0.3.7", log(entry)), []);
  for (const text of [
    log(entry + " A new break."),
    log(entry, entry, "0.3.6"),
    log(entry + "\n  This also removes the replacement."),
    log(entry, entry + "\n  Previously removed on Windows only."),
    log("### Breaking", "### Breaking"),
    log(entry + "\n- Breaking: new problem."),
    log(entry, "```\n" + entry + "\n```"),
    log(entry).replace("Unreleased", "0.3.8"),
  ]) assert.equal(problems("0.3.7", text).length, 1, text);
  assert.equal(problems("0.3.8", log(entry)).length, 1);
});
