// A crate unit is bound to the lock of the Cargo workspace that owns it: the root Cargo.lock for a member of the root workspace,
// its own for a crate that declares [workspace]. Both sides (qualify and admission) asked for crates/<x>/Cargo.lock (rightkit#1505).
import assert from "node:assert/strict";
import test from "node:test";
import { committedCargoWorkspace, workspaceLock } from "../../packages/release/committed-cargo-workspace.mjs";
import { localAdmission } from "./local-admission.mjs";

const SHA = "a".repeat(40);
const FILES = {
  "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\nexclude = ["crates/rightkit-own"]\n',
  "Cargo.lock": "# root\n",
  "crates/rightkit-a/Cargo.toml": '[package]\nname = "rightkit-a"\nversion = "0.1.0"\n',
  "crates/rightkit-own/Cargo.toml": '[package]\nname = "rightkit-own"\nversion = "0.1.0"\n[workspace]\n',
  "crates/rightkit-own/Cargo.lock": "# own\n",
  "ci/gate.config.json": "{}",
};
const sourceOf = (files) => ({
  source: { sha: SHA, tree: "b".repeat(40) },
  readData(name) { if (!(name in files)) throw new Error(`candidate missing ${name}`); return Buffer.from(files[name]); },
});
const lockFailures = async (files, names) => {
  const manifest = { commit: SHA, registry: "crates", units: names.map((name) => ({ name, dir: `crates/${name}` })) };
  const candidate = { sourceSha: SHA, registry: "crates", units: names, assets: { packed: {} } };
  let failures;
  try { failures = (await localAdmission({ candidate, manifest, manifestSha256: "c".repeat(64), source: sourceOf(files), receipts: {}, packDir: "" })).failures; }
  catch (error) { failures = [error.message]; }
  return failures.filter((text) => /crate locks|Cargo\.lock/.test(text));
};

test("the governing lock: root for a member, its own for a crate with [workspace]", () => {
  const read = (file) => FILES[file] ?? null;
  assert.equal(workspaceLock(committedCargoWorkspace({ unitDir: "crates/rightkit-a", read })), "Cargo.lock");
  assert.equal(workspaceLock(committedCargoWorkspace({ unitDir: "crates/rightkit-own", read })), "crates/rightkit-own/Cargo.lock");
});

test("admission binds a root-workspace crate to the root lock and refuses when the governing lock is absent", async () => {
  assert.deepEqual(await lockFailures(FILES, ["rightkit-a", "rightkit-own"]), []);
  const { "Cargo.lock": _root, ...withoutRoot } = FILES;
  assert.match((await lockFailures(withoutRoot, ["rightkit-a"])).join("\n"), /rightkit-a has no Cargo\.lock to bind/);
  const { "crates/rightkit-own/Cargo.lock": _own, ...withoutOwn } = FILES;
  assert.match((await lockFailures(withoutOwn, ["rightkit-own"])).join("\n"), /rightkit-own has no crates\/rightkit-own\/Cargo\.lock to bind/);
});
