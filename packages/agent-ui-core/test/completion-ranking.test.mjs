import { test } from "node:test";
import assert from "node:assert/strict";
import { rankComposerCompletions, rankSkillCompletions } from "@rightkit/agent-ui-core/lib/composer/completionRanking";

const skill = (slug, description) => ({ slug, name: slug, description, enabled: true, valid: true, priority: 0 });

test("a long description that starts with or holds the query is listed, above scattered letters", () => {
  const starts = skill("aa", `deploy ${"x".repeat(260)}`);
  const holds = skill("bb", `${"x".repeat(200)} deploy`);
  const scattered = skill("cc", "d.e.p.l.o.y");
  const found = rankSkillCompletions([scattered, holds, starts], "deploy").map((item) => item.skill.slug);
  assert.deepEqual(found, ["bb", "aa", "cc"]);
});

test("matching commands that fill the list leave rows for skills", () => {
  const commands = Array.from({ length: 20 }, (_, n) => ({ name: `deploy-${n}`, usage: "", description: "" }));
  const found = rankComposerCompletions(commands, [skill("deploy", "")], "deploy");
  assert.equal(found.length, 12);
  assert.equal(found.at(-1).key, "skill:deploy");
  assert.equal(rankComposerCompletions(commands, [], "deploy").length, 12);
});
