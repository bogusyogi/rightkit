import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { evaluateQaAdoption } from "./qa-contract.mjs";

const KIT = "github.com/bogusyogi/rightkit/qa/go";
const HEAD = 'version = 1\napp = "demo"\n';
const ENTRY = '\n[[journey]]\nid = "J-001"\ntitle = "The hub opens"\nplatforms = ["macos"]\n';
const GO = 'go = { output = "qa-go/hub", dir = "qa/hub", test = "TestHubOpens" }\n';
const APP = {
  "journeys.toml": HEAD + ENTRY + GO,
  "qa/go.mod": `module example.test/app/qa\n\nrequire (\n\t${KIT} v0.0.0-20261223175825-1102efe66da4 // the kit\n)\n`,
  "qa/hub/hub_test.go": "package hub\n\nfunc TestHubOpens(t *testing.T) {}\nfunc TestHubCloses(t *testing.T) {}\n",
};
const adoption = (t, change = {}) => {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "rk-go-lane-"));
  t.after(() => fs.rmSync(base, { recursive: true, force: true }));
  const root = path.join(base, "app");
  for (const [file, text] of Object.entries({ ...APP, ...change })) {
    if (text === null) continue;
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), text);
  }
  return evaluateQaAdoption({ appRoot: root, app: "demo" }, { versions: {}, remote: () => null });
};

test("an app whose journeys run on the published Go kit has a QA lane", (t) => {
  const passes = {
    "one test": {},
    "a list of tests": { "journeys.toml": HEAD + ENTRY + GO.replace('"TestHubOpens"', '["TestHubOpens", "TestHubCloses"]') },
    "an output in a folder": { "journeys.toml": HEAD + ENTRY + GO.replace("qa-go/hub", "demo-qa-go/journeys/hub.test") },
    "beside a declared one": { "journeys.toml": HEAD + ENTRY + GO + ENTRY.replace("J-001", "J-002") + 'state = "declared"\n' },
    "require on one line, Windows line ends": { "qa/go.mod": `module example.test/app/qa\r\n\r\nrequire ${KIT} v0.0.1\r\n` },
  };
  for (const [name, change] of Object.entries(passes)) {
    const { lane, refusals } = adoption(t, change);
    assert.deepEqual([lane, refusals], [["Go journeys (journeys.toml, 1)"], []], name);
  }
});

test("a Go lane that runs nothing, or not on the published kit, is no lane", (t) => {
  const list = (text) => ({ "journeys.toml": text });
  const cases = {
    "only declared": list(`${HEAD}${ENTRY}state = "declared"\n`),
    "declared, yet naming a test": list(`${HEAD}${ENTRY}state = "declared"\n${GO}`),
    "an unknown state": list(`${HEAD}${ENTRY}state = "bogus"\n${GO}`),
    "no list": list(null),
    "a list that does not parse": list("[[journey]\n"),
    "no version": list(`app = "demo"\n${ENTRY}${GO}`),
    "no title": list(HEAD + ENTRY.replace(/title.*\n/, "") + GO),
    "an id twice": list(HEAD + ENTRY + GO + ENTRY + GO),
    "no output": list(HEAD + ENTRY + GO.replace('output = "qa-go/hub", ', "")),
    "an output that climbs out": list(HEAD + ENTRY + GO.replace("qa-go/hub", "qa-go/../hub")),
    "one listed test is missing": list(HEAD + ENTRY + GO.replace('"TestHubOpens"', '["TestHubOpens", "TestGone"]')),
    "the named test is only a comment": { "qa/hub/hub_test.go": "package hub\n\n// func TestHubOpens(t *testing.T) {}\n" },
    "a function that is no test": { "qa/hub/hub_test.go": "package hub\n\nfunc TestHubOpens() {}\n" },
    "a file Go never builds": { "qa/hub/hub_test.go": `//go:build ignore\n\n${APP["qa/hub/hub_test.go"]}` },
    "another module": { "qa/go.mod": "module example.test/app/qa\n" },
    "the kit only in a comment": { "qa/go.mod": `module example.test/app/qa\n\n// require ${KIT} v0.0.1\n` },
    "a local kit": { "qa/go.mod": `${APP["qa/go.mod"]}\nreplace ${KIT} => ../../rightkit/qa/go\n` },
    "a local kit, quoted": { "qa/go.mod": `${APP["qa/go.mod"]}\nreplace "${KIT}" => ../x\n` },
    "a local kit through go.work": { "go.work": "go 1.25\n\nuse (\n\t./qa\n\t../rightkit/qa/go\n)\n" },
    "the kit in an outer module only": { "qa/hub/go.mod": "module example.test/app/qa/hub\n" },
    "a folder outside the app": {
      ...list(HEAD + ENTRY + GO.replace("qa/hub", "../other/qa/hub")),
      "../other/qa/go.mod": APP["qa/go.mod"], "../other/qa/hub/hub_test.go": APP["qa/hub/hub_test.go"],
    },
    "a folder outside the app, Windows form": list(HEAD + ENTRY + GO.replace('"qa/hub"', "'..\\other\\qa\\hub'")),
  };
  for (const [name, change] of Object.entries(cases)) assert.match(adoption(t, change).refusals.join(), /has no QA lane/, name);
});
