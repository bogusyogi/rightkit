import test from "node:test";
import assert from "node:assert/strict";
import { refreshed } from "../refresh-registry-record.mjs";

test("the registry record is set from what each registry serves; names are never added or removed; lookup errors are reported", async () => {
  const record = { registry: { npm: { "@rightkit/release": "0.6.104", "@rightkit/qa": "0.7.0" }, cargo: { "rightkit-qa": "0.10.25", "rightkit-x": "1.0.0" } } };
  const npm = (name) => (name === "@rightkit/release" ? { version: "0.6.118" } : { version: "0.7.0" });
  const crates = async (name) => (name === "rightkit-qa" ? { version: "0.10.26" } : { error: "crates.io HTTP 503" });
  const { next, changes, errors } = await refreshed(record, { npm, crates });
  assert.equal(next.registry.npm["@rightkit/release"], "0.6.118");
  assert.equal(next.registry.cargo["rightkit-qa"], "0.10.26");
  assert.equal(next.registry.cargo["rightkit-x"], "1.0.0", "an entry whose lookup failed is left as it was");
  assert.deepEqual(Object.keys(next.registry.npm), Object.keys(record.registry.npm));
  assert.deepEqual(changes, ["npm @rightkit/release: 0.6.104 -> 0.6.118", "cargo rightkit-qa: 0.10.25 -> 0.10.26"]);
  assert.deepEqual(errors, ["cargo rightkit-x: crates.io HTTP 503"]);
  assert.equal(record.registry.npm["@rightkit/release"], "0.6.104", "the input is not mutated");
});
