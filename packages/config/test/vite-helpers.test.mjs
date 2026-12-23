import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { katexWoff2Only, nodeStreamAlias } from "../dist/vite.js";

const KATEX_CSS = "/app/node_modules/katex/dist/katex.min.css";
const KATEX_RULE =
  'src:url(a.woff2) format("woff2"),url(a.woff) format("woff"),url(a.ttf) format("truetype");';

function transform(code, id) {
  const plugin = katexWoff2Only();
  return plugin.transform.call({ error: (message) => { throw new Error(message); } }, code, id);
}

test("the KaTeX stylesheet keeps only the woff2 source of each face", () => {
  const out = transform(KATEX_RULE, KATEX_CSS);
  assert.equal(out.code, 'src:url(a.woff2) format("woff2");');
  assert.equal(out.map, null);
});

test("another stylesheet is left alone", () => {
  assert.equal(transform(KATEX_RULE, "/app/src/styles.css"), null);
});

test("a KaTeX stylesheet with no woff or ttf source is returned unchanged, as null", () => {
  assert.equal(transform('src:url(a.woff2) format("woff2");', KATEX_CSS), null);
});

test("the stream alias points at the browser shim beside the helper", () => {
  const alias = nodeStreamAlias();
  assert.equal(alias.find, "stream");
  assert.match(alias.replacement, /browser-stream-shim\.js$/);
  assert.equal(existsSync(alias.replacement), true);
});
