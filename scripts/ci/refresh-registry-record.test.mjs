import test from "node:test";
import assert from "node:assert/strict";
import { cratesLatest, refreshed } from "../refresh-registry-record.mjs";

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

test("a crate's newest version comes from the crates.io index: stable and unyanked, compared by number", async () => {
  const lines = [["0.9.0", false], ["0.10.2", false], ["0.10.3", true], ["0.11.0-rc.1", false]].map(([vers, yanked]) => JSON.stringify({ name: "rightkit-x", vers, yanked })).join("\n");
  const asked = [];
  const get = (status) => async (url) => { asked.push(url); return new Response(lines, { status }); };
  assert.deepEqual(await cratesLatest("rightkit-x", get(200)), { version: "0.10.2" });
  assert.deepEqual(asked, ["https://index.crates.io/ri/gh/rightkit-x"]);
  assert.match((await cratesLatest("rightkit-x", get(429))).error, /HTTP 429/);
});
