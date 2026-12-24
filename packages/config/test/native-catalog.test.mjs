import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { catalogEntries, generateNativeCatalog } from "../native-catalog/index.mjs";

const unit = (value) => ({ stringUnit: { value } });
const mac = { b: { localizations: { fr: unit("bé"), de: unit("be") } }, a: { localizations: { fr: unit("à") } } };
const own = { fromMac: ["b", "a"], overrides: { b: { de: "Be" } }, strings: { c: { fr: "cé" } } };
const languages = ["fr", "de"];

test("rows merge the catalog, the overrides and the own strings in key order", () => {
  assert.deepEqual(catalogEntries({ mac, own, languages }), [["a", ["à", ""]], ["b", ["bé", "Be"]], ["c", ["cé", ""]]]);
});

test("a key the catalog lacks, a doubled key, a stray override and an unknown language are refused", () => {
  const of = (change) => () => catalogEntries({ mac, own: { ...own, ...change }, languages });
  assert.throws(of({ fromMac: ["z"], overrides: {} }), /not in/);
  assert.throws(of({ strings: { a: {} } }), /also taken/);
  assert.throws(of({ overrides: { c: { fr: "x" } } }), /override for a key/);
  assert.throws(of({ overrides: { b: { xx: "x" } } }), /unknown language xx/);
});

test("only the table's rows are written, with the file's line endings, and a check writes nothing", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-catalog-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, "mac.json"), JSON.stringify({ strings: mac }));
  fs.writeFileSync(path.join(root, "own.json"), JSON.stringify(own));
  const before = "// head\r\nconst TABLE: &[(&str, [&str; 2])] = &[\r\n    (\"old\", [\"\", \"\"]),\r\n];\r\n// tail\r\n";
  fs.writeFileSync(path.join(root, "table.rs"), before);
  const config = { root, mac: "mac.json", own: "own.json", target: "table.rs", table: "TABLE", languages, command: "generate", label: "strings" };
  const quiet = { log: () => {}, error: () => {} };
  const read = () => fs.readFileSync(path.join(root, "table.rs"), "utf8");

  assert.equal(generateNativeCatalog(config, { ...quiet, check: true }), 1);
  assert.equal(read(), before);
  assert.equal(generateNativeCatalog(config, quiet), 0);
  const row = (key, list) => `    (\r\n        "${key}",\r\n        [${list}],\r\n    ),\r\n`;
  assert.equal(read(), `// head\r\nconst TABLE: &[(&str, [&str; 2])] = &[\r\n${row("a", '"à", ""')}${row("b", '"bé", "Be"')}${row("c", '"cé", ""')}];\r\n// tail\r\n`);
  assert.equal(generateNativeCatalog(config, { ...quiet, check: true }), 0);
});
