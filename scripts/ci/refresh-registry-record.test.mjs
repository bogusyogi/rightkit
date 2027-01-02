import test from "node:test";
import assert from "node:assert/strict";
import { cratesLatest, npmLatest, refreshed } from "../refresh-registry-record.mjs";

test("the registry record is set from what each registry serves; recorded names stay; lookup errors are reported", async () => {
  const record = { registry: { npm: { "@rightkit/logs": "0.2.1", "@rightkit/qa": "0.7.0" }, cargo: { "rightkit-qa": "0.10.25", "rightkit-x": "1.0.0" } } };
  const npm = (name) => (name === "@rightkit/logs" ? { version: "0.2.2" } : { version: "0.7.0" });
  const crates = async (name) => (name === "rightkit-qa" ? { version: "0.10.26" } : { error: "crates.io HTTP 503" });
  const { next, changes, errors } = await refreshed(record, { npm, crates });
  assert.equal(next.registry.npm["@rightkit/logs"], "0.2.2");
  assert.equal(next.registry.cargo["rightkit-qa"], "0.10.26");
  assert.equal(next.registry.cargo["rightkit-x"], "1.0.0", "an entry whose lookup failed is left as it was");
  assert.deepEqual(Object.keys(next.registry.npm), Object.keys(record.registry.npm));
  assert.deepEqual(changes, ["npm @rightkit/logs: 0.2.1 -> 0.2.2", "cargo rightkit-qa: 0.10.25 -> 0.10.26"]);
  assert.deepEqual(errors, ["cargo rightkit-x: crates.io HTTP 503"]);
  assert.equal(record.registry.npm["@rightkit/logs"], "0.2.1", "the input is not mutated");
});

test("a crate's newest version comes from the crates.io index: stable and unyanked, compared by number", async () => {
  const lines = [["0.9.0", false], ["0.10.2", false], ["0.10.3", true], ["0.11.0-rc.1", false]].map(([vers, yanked]) => JSON.stringify({ name: "rightkit-x", vers, yanked })).join("\n");
  const asked = [];
  const get = (status) => async (url) => { asked.push(url); return new Response(lines, { status }); };
  assert.deepEqual(await cratesLatest("rightkit-x", get(200)), { version: "0.10.2" });
  assert.deepEqual(asked, ["https://index.crates.io/ri/gh/rightkit-x"]);
  assert.match((await cratesLatest("rightkit-x", get(429))).error, /HTTP 429/);
});

test("a unit its registry serves for the first time is added in order; one it does not serve is left out without an error", async () => {
  const record = { registry: { npm: {}, cargo: { "rightkit-b": "1.0.0", "rightkit-gone": "0.1.0" } } };
  const crates = async (name) => ({ "rightkit-a": { version: "0.1.0" }, "rightkit-b": { version: "1.0.0" } })[name] ?? { error: "no stable version", absent: true };
  const { next, changes, errors } = await refreshed(record, { crates, units: { cargo: ["rightkit-b", "rightkit-unpublished", "rightkit-a"] } });
  assert.deepEqual(Object.entries(next.registry.cargo), [["rightkit-a", "0.1.0"], ["rightkit-b", "1.0.0"], ["rightkit-gone", "0.1.0"]]);
  assert.deepEqual(changes, ["cargo rightkit-a: new -> 0.1.0"]);
  assert.deepEqual(errors, ["cargo rightkit-gone: no stable version"], "a recorded name its registry no longer serves is reported");
});

test("only npm's own 'not found' means a package is unpublished", async () => {
  const answer = (stderr) => npmLatest("@rightkit/x", async () => ({ status: 1, stdout: "", stderr }));
  assert.equal((await answer("ERR_PNPM_FETCH_404  E404 Not Found")).absent, true);
  assert.equal((await answer("ECONNRESET")).absent, undefined);
});

test("a crate whose every version is yanked keeps its entry and does not stop the refresh; one that is gone is reported", async () => {
  const index = (vers, yanked) => JSON.stringify({ name: "x", vers, yanked });
  const served = { "rightkit-live": index("0.2.0", false), "rightkit-yanked": `${index("0.3.0", true)}\n${index("0.3.1", true)}` };
  const get = async (url) => { const text = served[url.split("/").at(-1)]; return new Response(text ?? "", { status: text ? 200 : 404 }); };
  const record = { registry: { npm: {}, cargo: { "rightkit-gone": "0.1.0", "rightkit-live": "0.1.0", "rightkit-yanked": "0.3.1" } } };
  const { next, changes, errors } = await refreshed(record, { crates: (name) => cratesLatest(name, get) });
  assert.deepEqual(next.registry.cargo, { "rightkit-gone": "0.1.0", "rightkit-live": "0.2.0", "rightkit-yanked": "0.3.1" });
  assert.deepEqual(changes, ["cargo rightkit-live: 0.1.0 -> 0.2.0"]);
  assert.equal(errors.length, 1);
  assert.match(errors[0], /rightkit-gone/);
});
