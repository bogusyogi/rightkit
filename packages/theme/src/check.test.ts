import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { scanHardcodedColors } from "./check.js";
import { scanHardcodedColorsInTree } from "./node.js";

const banned = { literals: /#111722\b|0x11,\s*0x17,\s*0x22/gi, approvedContexts: [], approvedValues: [] };

test("a banned colour is found in any notation the literals name, even as a custom property", () => {
  const source = "--bg: #111722;\nColor(0x11, 0x17, 0x22)\n--ok: #0b0b0a;";
  assert.deepEqual(scanHardcodedColors("a.css", source, banned).map((found) => found.line), [1, 2]);
});

test("an approved block ends at its closing brace", () => {
  const source = '[data-palette="x"] {\n  --bg: #111722;\n}\n.after { color: #111722; }';
  const found = scanHardcodedColors("a.css", source, { ...banned, approvedBlocks: /data-palette="x"/ });
  assert.deepEqual(found.map((finding) => finding.line), [4]);
});

test("a tree scan skips exempt files and build folders and names a missing root", () => {
  const root = mkdtempSync(join(tmpdir(), "theme-scan-"));
  for (const file of ["src/a.ts", "src/exempt.ts", "src/target/b.ts", "src/c.md"]) {
    mkdirSync(join(root, file, ".."), { recursive: true });
    writeFileSync(join(root, file), "#111722");
  }
  const report = scanHardcodedColorsInTree(root, { ...banned, scanRoots: ["src", "gone"], extensions: [".ts"], exempt: ["src/exempt.ts"] });
  assert.deepEqual(report.findings.map((finding) => finding.file), ["src/a.ts"]);
  assert.deepEqual(report.missing, ["gone"]);
  assert.deepEqual(report.empty, []);
  mkdirSync(join(root, "docs"));
  assert.deepEqual(scanHardcodedColorsInTree(root, { ...banned, scanRoots: ["docs"], extensions: [".ts"] }).empty, ["docs"]);
  assert.throws(() => scanHardcodedColorsInTree(root, { ...banned, scanRoots: [], extensions: [".ts"] }), /no folder/);
  rmSync(root, { recursive: true, force: true });
});
