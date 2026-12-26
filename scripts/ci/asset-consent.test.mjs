// asset-consent: a publication runs a crate that ci/asset-gated.json lists without its assets only when the request names it, and the
// summary says so. The systems and the asset plan are stand-ins here; the real ones are checked by publish-crate-owner's contract test.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { consent, main, namesOf } from "./asset-consent.mjs";

const SYSTEMS = { "rightkit-a": ["linux", "macos"], "rightkit-b": ["linux"], "rightkit-c": ["windows"], "rightkit-d": ["linux"] };
const systemsOf = (crate) => {
  if (!Object.hasOwn(SYSTEMS, crate)) throw new Error(`unknown crate "${crate}"`);
  return SYSTEMS[crate];
};
// rightkit-a and rightkit-b run without their assets; rightkit-c and rightkit-d are provided everywhere.
const planOf = (crate) => (crate === "rightkit-a" || crate === "rightkit-b" ? { requireAssets: "0", reason: `needs the tool of ${crate}` } : { requireAssets: "1" });

test("an unnamed crate that runs without its assets is refused, once for each system, with the ci/asset-gated.json text", () => {
  const { refused, published } = consent({ crates: ["rightkit-a"], named: [], systemsOf, planOf });
  assert.equal(refused.length, 2);
  assert.match(refused[0], /^rightkit-a on linux runs without its assets \(ci\/asset-gated\.json: needs the tool of rightkit-a\); name it in allow_missing_assets/);
  assert.match(refused[1], /^rightkit-a on macos runs without its assets/);
  assert.deepEqual(published, []);
});

test("a named crate that runs without its assets is published, and each of its systems is kept with the reason", () => {
  const { refused, published } = consent({ crates: ["rightkit-a"], named: ["rightkit-a"], systemsOf, planOf });
  assert.deepEqual(refused, []);
  assert.deepEqual(published, [{ crate: "rightkit-a", runs: [{ system: "linux", reason: "needs the tool of rightkit-a" }, { system: "macos", reason: "needs the tool of rightkit-a" }] }]);
});

test("a crate that runs with its assets needs no name and is published without a refusal", () => {
  assert.deepEqual(consent({ crates: ["rightkit-c", "rightkit-d"], named: [], systemsOf, planOf }), { refused: [], published: [] });
});

test("a name that the request does not publish is refused", () => {
  const { refused } = consent({ crates: ["rightkit-b"], named: ["rightkit-a"], systemsOf, planOf });
  assert.ok(refused.includes("allow_missing_assets names rightkit-a, which this publication does not publish"), refused.join("\n"));
  assert.ok(refused.some((line) => line.startsWith("rightkit-b on linux runs without its assets")), "the unnamed gated crate is still refused");
});

test("a name that the request publishes but ci/asset-gated.json does not list as gated is refused", () => {
  const { refused, published } = consent({ crates: ["rightkit-c"], named: ["rightkit-c"], systemsOf, planOf });
  assert.deepEqual(refused, ["allow_missing_assets names rightkit-c, which ci/asset-gated.json does not list as running without its assets on any system it is checked on"]);
  assert.deepEqual(published, []);
});

test("a malformed name is refused, and a crate the system list cannot read is refused by its error", () => {
  assert.deepEqual(consent({ crates: [], named: ["Rightkit_A"], systemsOf, planOf }).refused, ['allow_missing_assets: "Rightkit_A" is not a crate name', "allow_missing_assets names Rightkit_A, which this publication does not publish"]);
  const { refused } = consent({ crates: ["rightkit-zz"], named: [], systemsOf, planOf });
  assert.deepEqual(refused, ['rightkit-zz: unknown crate "rightkit-zz"']);
});

test("names are read from a string separated by spaces; an empty input names nothing", () => {
  assert.deepEqual(namesOf("rightkit-a  rightkit-b"), ["rightkit-a", "rightkit-b"]);
  assert.deepEqual(namesOf(""), []);
  assert.deepEqual(namesOf(undefined), []);
});

test("main: an unnamed gated crate exits 1 with an error line; the named one exits 0 and writes its line to the step summary", () => {
  const errors = [];
  const log = { error: (line) => errors.push(line), log() {} };
  assert.equal(main({ CRATES: "rightkit-a", ALLOW_MISSING_ASSETS: "" }, { systemsOf, planOf, log }), 1);
  assert.equal(errors.length, 2);
  assert.match(errors[0], /^::error::rightkit-a on linux runs without its assets/);

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "asset-consent-"));
  try {
    const summary = path.join(dir, "summary.md");
    assert.equal(main({ CRATES: "rightkit-a", ALLOW_MISSING_ASSETS: "rightkit-a", GITHUB_STEP_SUMMARY: summary }, { systemsOf, planOf, log: { error() {}, log() {} } }), 0);
    assert.equal(fs.readFileSync(summary, "utf8"), "published without these tests: rightkit-a (linux, macos: needs the tool of rightkit-a)\n");
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
