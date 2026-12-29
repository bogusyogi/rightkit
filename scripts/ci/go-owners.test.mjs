import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { assertSomethingSelected, parseSelectTokens, planHost, requiredShardCommands } from "./shards.mjs";
import { goOwners, selectGo } from "./go-owners.mjs";

const current = goOwners(fs.readFileSync(new URL("../../.gate.toml", import.meta.url), "utf8"));
const names = [...current.keys()];
const owners = ["r2-upload-go", "right-stage-go"];

test("the Go-only changes in af15f6c519 require both owners on both hosts", () => {
  const paths = ["r2-upload/direct/direct_test.go", "r2-upload/direct/sign.go", "right-stage/README.md", "right-stage/main.go", "right-stage/main_test.go"];
  const go = selectGo(current, current, paths);
  assert.deepEqual(go, owners);
  const selection = { go, rust: { test: [], check: [] }, npm: { test: [] }, root: [], swift: [] };
  assertSomethingSelected([selection]);
  for (const host of ["macos", "windows"]) {
    const { shards, closure } = planHost({ host, label: host, universe: { go: names }, selection });
    assert.equal(closure.length, 0);
    assert.equal(shards.length, 1);
    assert.equal(shards[0].tokens, "go:r2-upload-go go:right-stage-go");
    assert.deepEqual(parseSelectTokens(shards[0].tokens, { go: names }).go, owners);
    assert.deepEqual(requiredShardCommands(shards[0].tokens), [
      { unit: "gate:go-fetch", command: "gate fetch . --workspace r2-upload-go --workspace right-stage-go" },
      { unit: "gate:root", command: "gate build . --workspace r2-upload-go --workspace right-stage-go" },
    ]);
  }
  assert.throws(() => parseSelectTokens("go:unlisted", { go: names }), /not a known go unit/);
  assert.throws(() => planHost({ host: "macos", label: "mac", universe: { go: [go[0]] }, selection }), /does not cover/);
});

test("Go owners include shared reads, removals, both sides of moves & only changed recipes", () => {
  assert.deepEqual(selectGo(current, current, ["packages/agent-ui-web/index.ts"]), ["qa-owner-go"]);
  assert.deepEqual(selectGo(current, current, ["other/r2-upload/main.go", "right-stage-old/t.go", "docs/news.md"]), []);
  assert.deepEqual(selectGo(current, current, ["right-stage/removed.go", "plugin-install/added.go"]), ["plugin-install-go", "right-stage-go"]);
  const old = goOwners('[workspace.worker]\nkind="go"\ndir="before"\nextra_reads=["shared", "shared2"]\n');
  const now = goOwners('[workspace.worker]\nkind="go"\ndir="after"\n[workspace.other]\nkind="go"\ndir="elsewhere"\n');
  assert.deepEqual(selectGo(now, old, ["before/main.go"]), ["worker"]);
  assert.deepEqual(selectGo(now, old, ["shared/input"]), ["worker"]);
  assert.deepEqual(selectGo(now, old, [".gate.toml"]), ["other", "worker"]);
  assert.deepEqual(selectGo(current, current, [".gate.toml"]), []);
  assert.deepEqual(selectGo(current, current, ["go.work.sum"]), [...names].sort());
});
