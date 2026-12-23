import assert from "node:assert/strict";
import { test } from "node:test";
import { analyse, buildRules, check, codeOnly, commentsOf, count, languageOf, list, runComments, stripText, verify } from "../lib/comments.mjs";
import { mkdtempSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { git, makeRepo, read, write } from "./helpers.mjs";

const found = (file, src) => commentsOf(file, src).map((c) => c.text);
const yes = (file, src) => assert.deepEqual(found(file, src), ["// yes"], src);
const lines = (file, src) => analyse(file, src).lines;
const baselineFiles = (root) => JSON.parse(read(root, "ci/comment-baseline.json")).files;

test("go, TOML, YAML and CSS are counted only when the baseline names the extension", () => {
  const sources = {
    "a.go": "// plain\n//go:build linux\nvar s = `// no`\n",
    "b.toml": '# plain\nkey = """\n# no\n"""\n',
    "c.yml": "# plain\n",
    "d.css": "/* plain */\na { background: url(//no); }\n",
  };
  const baseline = JSON.stringify({ files: { "a.go": 1, "b.toml": 1, "c.yml": 1, "d.css": 1 }, extensions: ["go", "toml", "yml", "css"] });
  const root = makeRepo({ ...sources, "ci/comment-baseline.json": baseline });
  git(root, "add", "-A");
  const plain = makeRepo(sources);
  git(plain, "add", "-A");
  assert.equal(count(plain, buildRules()).out.at(-1), "0\tcomment lines in 0 files");
  assert.equal(check(root).code, 0);
  assert.equal(check(root, { update: true }).code, 0);
  assert.deepEqual(baselineFiles(root), { "a.go": 1, "b.toml": 1, "c.yml": 1, "d.css": 1 });
  assert.deepEqual(JSON.parse(read(root, "ci/comment-baseline.json")).extensions, ["go", "toml", "yml", "css"]);
});

test("rust strings, raw strings and char literals hide comment markers", () => {
  yes("a.rs", 'let s = "// no"; // yes');
  yes("a.rs", 'let s = r#"a "// no" b"#; // yes');
  yes("a.rs", 'let s = br"// no"; // yes');
  yes("a.rs", 'let s = cr"// no"; // yes');
  yes("a.rs", 'let var = "a"; // yes');
  yes("a.rs", "let a: &'a str = \"'\"; // yes");
  yes("a.rs", "let c = '\"'; // yes");
  yes("a.rs", "let c = '\\''; // yes");
  yes("a.rs", "let e = '\u{1F600}'; let s = \"日本 // no\"; // yes");
});

test("rust block comments nest", () => {
  assert.deepEqual(found("a.rs", "a // x\n/* b /* c */ d */ e"), ["// x", "/* b /* c */ d */"]);
});

test("js strings, urls, regexes and templates hide comment markers", () => {
  yes("a.js", 'const a = "http://x"; // yes');
  yes("a.js", "const s = 'a // no'; // yes");
  yes("a.js", "const a = b / c; // yes");
  yes("a.js", "const r = /\\/\\/ no/g; // yes");
  yes("a.js", "const r = /[//]/; // yes");
  yes("a.js", "return /[//]/.test(x); // yes");
  yes("a.js", "const t = `a ${ `b ${x} // no` } // no2`; // yes");
  assert.deepEqual(found("a.js", "/* a /* b */ c */"), ["/* a /* b */"]);
});

test("swift raw strings and interpolation, kotlin templates", () => {
  yes("a.swift", 'let a = #"// no"# // yes');
  yes("a.swift", 'let a = "x\\(f("// no"))y" // yes');
  yes("a.swift", 'let a = """\n// no\n""" // yes');
  yes("a.kt", 'val a = "${"// no"}" // yes');
  yes("a.kt", 'val m = """a // no\nb""" // yes');
  assert.deepEqual(found("a.swift", "/* a /* b */ c */ let x = 1"), ["/* a /* b */ c */"]);
});

test("hash comments need whitespace or line start; strings and heredocs hide #", () => {
  assert.deepEqual(found("a.sh", 'echo "a # b" # yes\nx=a#b\necho $# \n'), ["# yes"]);
  assert.deepEqual(found("a.sh", "#!/bin/sh\n# yes"), ["# yes"]);
  assert.deepEqual(found("a.sh", "cat <<EOF\n# not a comment\nEOF\n# yes\n"), ["# yes"]);
  assert.deepEqual(found("a.py", "x = '#no'\ny = \"\"\"\n# no\n\"\"\"\n# yes\n"), ["# yes"]);
  assert.deepEqual(found("a.ps1", "a\n<#\nblock # inside\n#>\nb # yes"), ["<#\nblock # inside\n#>", "# yes"]);
});

test("a shebang on the first line is not a comment", () => {
  assert.deepEqual(found("a.sh", "#!/usr/bin/env bash\nx=1\n"), []);
  assert.deepEqual(found("a.py", "#!/usr/bin/env python3\n# c\n"), ["# c"]);
});

test("required comments are not counted: SAFETY, Safety section, directives", () => {
  assert.equal(lines("a.rs", "// SAFETY: x\nunsafe {}\n"), 0);
  assert.equal(lines("a.rs", "// safety note\nunsafe {}\n"), 0);
  assert.equal(lines("a.rs", "/// # Safety\n/// caller checks\nunsafe fn f() {}\n"), 0);
  assert.equal(lines("a.rs", "// SAFETYX\nfn f() {}\n"), 1);
  assert.equal(lines("a.rs", "// plain\nfn f() {}\n"), 1);
  assert.equal(lines("a.js", "// eslint-disable-next-line no-x\nfoo();\n"), 0);
  assert.equal(lines("a.ts", "// @ts-expect-error y\nbar();\n"), 0);
  assert.equal(lines("a.ts", '/// <reference types="node" />\n'), 0);
  assert.equal(lines("a.js", "/** @param {string} x */\nfunction f(x) {}\n"), 0);
  assert.equal(lines("a.js", "// plain\n"), 1);
  assert.equal(lines("a.swift", "// swift-tools-version:5.9\n"), 0);
  assert.equal(lines("a.swift", "// swiftlint:disable all\n"), 0);
  assert.equal(lines("a.kt", "// ktlint-disable\n"), 0);
  assert.equal(lines("a.sh", "# shellcheck disable=SC2086\nx\n"), 0);
  assert.equal(lines("a.ps1", "#requires -Version 5\n"), 0);
  assert.equal(lines("a.rs", "// @ts-expect-error x\n"), 1);
});

test("SAFETY opens its own group, a following plain line joins it", () => {
  const a = analyse("a.rs", "// one\n// two\nlet x = 1; // trailing\n// SAFETY: a\n// SAFETY: b\nunsafe {}");
  assert.equal(a.groups.length, 4);
  assert.equal(a.groups[0].text, "// one\n// two");
  assert.equal(a.groups[1].ownLine, false);
  assert.equal(a.lines, 3);
  const joined = analyse("a.rs", "// SAFETY: a\n// more\nunsafe {}");
  assert.equal(joined.groups.length, 1);
  assert.equal(joined.lines, 0);
});

test("clap doc comments are required only on clap items", () => {
  const src = "#[derive(Parser)]\nstruct Cli {\n    /// Root folder.\n    root: String,\n    // plain\n    //// banner\n}\n\n/// Adds.\nfn add() {}\n";
  assert.equal(analyse("a.rs", src).lines, 3);
  const { text } = stripText("a.rs", src);
  assert.match(text, /\/\/\/ Root folder\./);
  assert.doesNotMatch(text, /\/\/\/ Adds\./);
});

test("strip drops own-line comments, trims trailing ones and collapses blanks", () => {
  const src = "fn a() {\n    // gone\n    let x = 1; // gone too\n    // SAFETY: keep\n    unsafe {}\n\n    // gone\n\n}";
  const { text, removed } = stripText("a.rs", src);
  assert.equal(text, "fn a() {\n    let x = 1;\n    // SAFETY: keep\n    unsafe {}\n}");
  assert.equal(removed, 4);
});

test("strip never touches code that merely looks like a comment", () => {
  const src = 'const url = "http://x.test/a#b"; // gone\nconst r = /\\/\\/ keep/g;\n';
  assert.equal(stripText("a.js", src).text, 'const url = "http://x.test/a#b";\nconst r = /\\/\\/ keep/g;\n');
});

test("strip keeps attributes and lint directives", () => {
  assert.equal(stripText("a.rs", "#![allow(clippy::too_many_arguments)]\n// gone\nfn a() {}\n").text, "#![allow(clippy::too_many_arguments)]\nfn a() {}\n");
  assert.equal(
    stripText("a.js", "// eslint-disable-next-line no-x\nfoo();\n// gone\nbar();\n").text,
    "// eslint-disable-next-line no-x\nfoo();\nbar();\n",
  );
  assert.equal(stripText("a.ts", "// @ts-expect-error y\nbar();\n").removed, 0);
});

test("codeOnly ignores comments and layout but sees token merges and code edits", () => {
  const a = "fn f() {\n    // note\n    g(1, 2,); // t\n}\n";
  const b = "fn f() {\n    g(1, 2);\n}\n";
  const c = "fn f() {\n    g(1, 3);\n}\n";
  assert.equal(codeOnly("x.rs", a), codeOnly("x.rs", b));
  assert.notEqual(codeOnly("x.rs", a), codeOnly("x.rs", c));
  assert.notEqual(codeOnly("x.rs", "fn f() { a/**/b }"), codeOnly("x.rs", "fn f() { ab }"));
});

test("language map", () => {
  assert.equal(languageOf("a.TS"), "js");
  assert.equal(languageOf("a/b.kts"), "kotlin");
  assert.equal(languageOf("a.mm"), "c");
  assert.equal(languageOf("a.ps1"), "hash");
  assert.equal(languageOf("Makefile"), null);
  assert.equal(languageOf("dir.d/file"), null);
});

test("check: adoption writes the baseline; the ratchet never raises and never adds a file", () => {
  const root = makeRepo({ "a.rs": "// one\n// two\nfn a() {}\n", "b.rs": "fn b() {}\n" });
  assert.equal(check(root).code, 1);
  assert.equal(check(root, { update: true }).code, 0);
  const baseline = JSON.parse(read(root, "ci/comment-baseline.json"));
  assert.deepEqual(baseline.files, { "a.rs": 2 });
  assert.equal(baseline.total, 2);
  assert.equal(baseline.rule, "no comments in code; a number here may only fall");
  assert.equal(check(root).code, 0);

  write(root, "a.rs", "// one\n// two\n// three\nfn a() {}\n");
  assert.equal(check(root).code, 1);
  const raised = check(root, { update: true });
  assert.equal(raised.code, 1);
  assert.match(raised.err.join("\n"), /RAISED a\.rs: 2 allowed, 3 found/);
  assert.deepEqual(baselineFiles(root), { "a.rs": 2 });

  write(root, "a.rs", "// one\nfn a() {}\n");
  assert.equal(check(root, { update: true }).code, 0);
  assert.deepEqual(baselineFiles(root), { "a.rs": 1 });

  write(root, "b.rs", "// new\nfn b() {}\n");
  assert.equal(check(root, { update: true }).code, 1);
  assert.deepEqual(baselineFiles(root), { "a.rs": 1 });

  write(root, "b.rs", "fn b() {}\n");
  write(root, "a.rs", "fn a() {}\n");
  assert.equal(check(root, { update: true }).code, 0);
  assert.deepEqual(baselineFiles(root), {});
});

test("check: outside patterns and vendor directories are not counted; outside survives --update", () => {
  const root = makeRepo({
    "vendor/x.rs": "// v\n",
    "node_modules/y.js": "// n\n",
    "gen/z.rs": "// g\n",
    "src/ok.rs": "fn a() {}\n",
    "ci/comment-baseline.json": `${JSON.stringify({ rule: "r", total: 0, files: {}, outside: ["^gen/"] }, null, 1)}\n`,
  });
  assert.equal(check(root).code, 0);
  assert.equal(check(root, { update: true }).code, 0);
  assert.deepEqual(JSON.parse(read(root, "ci/comment-baseline.json")).outside, ["^gen/"]);
});

test("check: baseline required entries keep a repository's tool-read comments", () => {
  const root = makeRepo({
    "a.rs": "//! crate docs\nfn a() {}\n",
    "ci/comment-baseline.json": `${JSON.stringify({ rule: "r", total: 0, files: {}, required: [{ lang: "rust", path: "^a\\.rs$", test: "^//!", why: "deny(missing_docs)" }] }, null, 1)}\n`,
  });
  assert.equal(check(root).code, 0);
});

test("list prints JSON lines with the required field", () => {
  const root = makeRepo({ "a.rs": "// x\nfn a() {}\n// SAFETY: y\nunsafe {}\n" });
  const rows = list(root, [], buildRules()).out.map((l) => JSON.parse(l));
  assert.equal(rows.length, 2);
  assert.equal(rows[0].required, null);
  assert.equal(rows[0].id, "a.rs:1");
  assert.equal(rows[0].next, "fn a() {}");
  assert.equal(typeof rows[1].required, "string");
});

test("count reports by language and total", () => {
  const root = makeRepo({ "a.rs": "// x\nfn a() {}\n", "b.js": "// y\n// z\n" });
  assert.deepEqual(count(root, buildRules()).out, ["2\tjs", "1\trust", "3\tcomment lines in 2 files"]);
});

test("without .git the tree is walked with .gitignore rules and lists what git would", () => {
  const files = {
    ".gitignore": "build/\n*.gen.js\n!keep.gen.js\n/top.js\n",
    "a.rs": "// x\nfn a() {}\n",
    "src/b.js": "// y\n",
    "src/c.gen.js": "// generated\n",
    "src/keep.gen.js": "// kept\n",
    "build/d.js": "// built\n",
    "top.js": "// top\n",
    "src/top.js": "// nested top\n",
    "sub/.gitignore": "local.js\n",
    "sub/local.js": "// local\n",
    "sub/e.js": "// e\n",
  };
  const withGit = makeRepo(files);
  const bare = mkdtempSync(path.join(os.tmpdir(), "rightkit-lint-bare-"));
  for (const [rel, content] of Object.entries(files)) write(bare, rel, content);
  const ids = (root) => list(root, [], buildRules()).out.map((l) => JSON.parse(l).id).sort();
  assert.deepEqual(ids(bare), ids(withGit));
  assert.deepEqual(ids(bare), ["a.rs:1", "src/b.js:1", "src/keep.gen.js:1", "src/top.js:1", "sub/e.js:1"]);
  assert.deepEqual(count(bare, buildRules()).out, count(withGit, buildRules()).out);
  assert.deepEqual(list(bare, ["src"], buildRules()).out.map((l) => JSON.parse(l).id).sort(), ["src/b.js:1", "src/keep.gen.js:1", "src/top.js:1"]);
  write(bare, ".git/config", "[core]\n\trepositoryformatversion = 0\n");
  assert.deepEqual(ids(bare), ids(withGit));
});

test("strip then verify passes; a code change fails verify; strip needs a path", () => {
  const root = makeRepo({ "a.rs": "fn a() {\n    // c\n    1\n}\n", "b.rs": "fn b() {}\n// c\n" });
  assert.throws(() => runComments("strip", { root, paths: [] }), /at least one path/);
  assert.match(runComments("strip", { root, paths: ["a.rs"] }).out.join("\n"), /1 lines removed/);
  assert.equal(read(root, "a.rs"), "fn a() {\n    1\n}\n");
  const ok = runComments("verify", { root, paths: [] });
  assert.equal(ok.code, 0);
  assert.match(ok.out.join("\n"), /1 changed file\(s\), 0 with a change that is not a comment or layout/);

  write(root, "a.rs", "fn a() {\n    2\n}\n");
  const bad = verify(root, [], buildRules());
  assert.equal(bad.code, 1);
  assert.match(bad.err.join("\n"), /CODE CHANGED a\.rs/);
  assert.match(bad.out.join("\n"), /1 with a change that is not a comment or layout/);
});

test("strip preserves CRLF; verify sees a merged token", () => {
  const root = makeRepo({ "a.rs": "// c\r\nfn a() {}\r\n", "b.rs": "fn f() { a/**/b }\n" });
  runComments("strip", { root, paths: ["a.rs"] });
  assert.equal(read(root, "a.rs"), "fn a() {}\r\n");
  write(root, "b.rs", "fn f() { ab }\n");
  assert.equal(verify(root, ["b.rs"], buildRules()).code, 1);
});
