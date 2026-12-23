import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { analyse, buildRules, check, codeOnly, commentsOf, strip, stripText, tracked } from "../lib/comments.mjs";
import { makeRepo, read, write } from "./helpers.mjs";

const store = fileURLToPath(new URL("../../../node_modules/.pnpm/", import.meta.url));
const dir = readdirSync(store).filter((name) => /^typescript@[56]\./.test(name)).sort().at(-1);
const typescript = path.join(store, dir, "node_modules", "typescript");
const strict = buildRules({ strict: { typescript } });
const texts = (file, src) => commentsOf(file, src, strict).map((c) => src.slice(c.start, c.end));
const counted = (file, src) => analyse(file, src, strict).lines;

test("strict mode reads css, java, c++ and psm1; only css is known without it", () => {
  const cases = { "a.css": '.a { content: "/* no */"; } /* yes */', "A.java": 'String s = "// no"; // yes', "a.cc": "int a; // yes", "a.cpp": "int a; /* yes */", "a.psm1": '$a = "# no" # yes' };
  for (const [file, src] of Object.entries(cases)) {
    assert.equal(texts(file, src).length, 1, file);
    assert.match(texts(file, src)[0], /yes/);
  }
  for (const file of ["A.java", "a.cc", "a.psm1"]) assert.equal(commentsOf(file, cases[file], buildRules()).length, 0, file);
});

test("strict keeps only the narrow directives", () => {
  assert.equal(counted("a.ts", "// eslint-disable-next-line\nx();\n"), 1);
  assert.equal(analyse("a.ts", "// eslint-disable-next-line\nx();\n").lines, 0);
  assert.equal(counted("a.ts", "// biome-ignore lint: x\nx();\n"), 0);
  assert.equal(counted("a.ts", "/** @type {number} */\nlet a;\n"), 1);
  assert.equal(counted("a.sh", "# shellcheck disable=SC1\ntrue\n"), 1);
  assert.equal(counted("a.sh", "#!/bin/sh\ntrue;# yes\n"), 1);
  assert.equal(counted("a.py", "x = 1  # noqa\n"), 0);
  assert.equal(counted("a.py", "# coding: utf-8\n"), 0);
  assert.equal(counted("a.py", "x = 1\ny = 2\n# coding: utf-8\n"), 1);
  assert.equal(counted("a.ps1", "#Requires -Version 7\n$a = 1 <# yes #>\n"), 1);
  assert.equal(counted("a.rs", "// SAFETY: ok\nunsafe {}\n"), 0);
  assert.equal(counted("a.rs", "#[derive(JsonSchema)]\n/// text\nstruct A;\n"), 0);
});

test("the TypeScript parser sees a comment after an apostrophe in JSX text", () => {
  assert.deepEqual(texts("a.tsx", "const a = <p>don't {x /* yes */}</p>;\n"), ["/* yes */"]);
});

test("python docstrings count, and a sole docstring is never stripped", () => {
  const src = 'def f():\n    """doc"""\n    return 1\n\ndef g():\n    """only"""\n';
  assert.equal(counted("a.py", src), 2);
  const out = stripText("a.py", src, strict).text;
  assert.equal(out.includes('"""doc"""'), false);
  assert.equal(out.includes('"""only"""'), true);
  assert.equal(codeOnly("a.py", src, strict), codeOnly("a.py", out, strict));
});

test("generated, build output and declaration files are left out", () => {
  const src = "// x\n";
  const root = makeRepo({ "a.ts": src, "src/generated/b.ts": src, "dist/c.js": src, "target/d.rs": src, "third_party/e.c": src, "x/third_party/f.c": src, "g.d.ts": src, "h.generated.swift": src });
  assert.deepEqual(tracked(root, [], strict), ["a.ts"]);
});

test("check enforces strict from the baseline and --update keeps the key", () => {
  const root = makeRepo({ "ci/comment-baseline.json": JSON.stringify({ total: 0, files: {}, strict: true }), "a.css": "a {}\n" });
  assert.equal(check(root).code, 0);
  assert.equal(check(root, { update: true }).code, 0);
  assert.equal(JSON.parse(read(root, "ci/comment-baseline.json")).strict, true);
  write(root, "a.css", "a {} /* new */\n");
  assert.equal(check(root).code, 1);
});

test("strict keeps the doc comments of a derive behind cfg_attr", () => {
  assert.equal(counted("a.rs", '#[cfg_attr(feature = "s", derive(JsonSchema))]\n/// text\nstruct A;\n'), 0);
});

test("strip leaves a space where a comment held two tokens apart, and none for a JSX container", () => {
  assert.equal(stripText("a.ts", "const a = typeof/* c */b;\n", strict).text, "const a = typeof b;\n");
  assert.equal(stripText("a.tsx", "const a = <p><b />{/* c */}<i /></p>;\n", strict).text, "const a = <p><b /><i /></p>;\n");
});

test("strip writes nothing when one file of the run would not survive it", () => {
  const good = "x = 1  # gone\n";
  const bad = 'def f():\n    """doc"""; return 1\n';
  const root = makeRepo({ "ci/comment-baseline.json": JSON.stringify({ files: {}, strict: true }), "a.py": good, "b.py": bad });
  assert.throws(() => strip(root, ["a.py", "b.py"], buildRules({ strict: true })), /b\.py/);
  assert.equal(read(root, "a.py"), good);
  assert.equal(read(root, "b.py"), bad);
});

test("a wrong typescript folder or strict value is refused", () => {
  assert.throws(() => buildRules({ strict: { typescript: "nowhere" } }), /cannot load/);
  const root = makeRepo({ "ci/comment-baseline.json": JSON.stringify({ files: {}, strict: "yes" }) });
  assert.throws(() => check(root), /strict is/);
});
