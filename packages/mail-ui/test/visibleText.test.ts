import test from "node:test";
import assert from "node:assert/strict";
import { bodyStats, displayBody, visibleText } from "../src/lib/visibleText";

test("visibleText marks bidi and invisible characters but keeps newline and tab", () => {
  assert.equal(visibleText("a\u202Eb"), "a\u27E6U+202E\u27E7b");
  assert.equal(
    visibleText("x\u200By\uFEFFz\u00ADw"),
    "x\u27E6U+200B\u27E7y\u27E6U+FEFF\u27E7z\u27E6U+00AD\u27E7w",
  );
  assert.equal(
    visibleText("\u061C\u2066\u2069\u2060"),
    "\u27E6U+061C\u27E7\u27E6U+2066\u27E7\u27E6U+2069\u27E7\u27E6U+2060\u27E7",
  );
  assert.equal(visibleText("a\u0007b\u0085c"), "a\u27E6U+0007\u27E7b\u27E6U+0085\u27E7c");
  assert.equal(visibleText("line\n\tindent caf\u00E9"), "line\n\tindent caf\u00E9");
});

test("bodyStats counts characters and lines", () => {
  assert.deepEqual(bodyStats("ab\r\ncd"), { chars: 5, lines: 2 });
  assert.deepEqual(bodyStats(""), { chars: 0, lines: 0 });
});

test("displayBody folds three or more blank lines and marks hidden text", () => {
  assert.equal(displayBody("a\n\n\n\n\nb"), "a\n[4 blank lines]\nb");
  assert.equal(displayBody("a\n\n\n\nb"), "a\n[3 blank lines]\nb");
  assert.equal(displayBody("a\n\n\nb"), "a\n\n\nb");
  assert.equal(displayBody("a\u202Eb"), "a\u27E6U+202E\u27E7b");
});
