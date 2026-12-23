import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { LegalDocumentBody } from "../dist/index.js";

test("extended markdown skips the host's title heading and the comments, and renders inline parts", () => {
  const html = renderToStaticMarkup(createElement(LegalDocumentBody, {
    content: "<!-- internal -->\n# Terms\n\n## Scope\nFirst  \nSecond **bold** `code`\n\n- item\n  continuation",
    format: "markdown",
    title: "Terms",
    markdown: "extended",
  }));
  assert.equal(html, "<h3>Scope</h3><p>First<br/>Second <strong>bold</strong> <code>code</code></p><ul><li>item continuation</li></ul>");
});

test("markdown never injects HTML and blocks unsafe link schemes", () => {
  const html = renderToStaticMarkup(createElement(LegalDocumentBody, {
    content: "<script>bad</script> [bad](javascript:bad) [ok](https://example.com)",
    format: "markdown",
  }));
  assert.ok(html.includes("&lt;script&gt;"));
  assert.ok(!html.includes("<script"));
  assert.ok(!html.includes('href="javascript:'));
  assert.ok(html.includes('href="https://example.com"'));
});

test("text format keeps the bytes, including comments and line breaks", () => {
  const html = renderToStaticMarkup(createElement(LegalDocumentBody, {
    content: "# Terms\n<!-- keep -->\n",
    format: "text",
    title: "Terms",
  }));
  assert.equal(html, '<pre class="rk-legal-gate__doc-text"># Terms\n&lt;!-- keep --&gt;\n</pre>');
});
