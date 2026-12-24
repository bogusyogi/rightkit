import { test } from "node:test";
import assert from "node:assert/strict";
import { escapeHtml } from "@rightkit/agent-ui-web/markdownSecurity";

test("escapeHtml escapes both quote kinds, ampersand and angle brackets", () => {
  assert.equal(escapeHtml(`a "b" 'c' & <d>`), "a &quot;b&quot; &#039;c&#039; &amp; &lt;d&gt;");
});

test("escapeHtml leaves other text as it is", () => {
  assert.equal(escapeHtml("plain text"), "plain text");
});
