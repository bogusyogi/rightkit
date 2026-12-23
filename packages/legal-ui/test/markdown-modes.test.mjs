import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { LegalDocumentBody } from "../dist/LegalDocumentBody.js";

const render = (content, markdown) => renderToStaticMarkup(createElement(LegalDocumentBody, { content, format: "markdown", markdown }));

test("legacy markdown keeps HTML comments as text", () => {
  assert.equal(
    render("<!-- internal -->\n# Terms\n\nBody text", "legacy"),
    "<p>&lt;!-- internal --&gt;</p><h2>Terms</h2><p>Body text</p>",
  );
});

test("legacy markdown starts a new paragraph for an indented list continuation", () => {
  assert.equal(render("- one\n  more\n- two", "legacy"), "<ul><li>one</li></ul><p>more</p><ul><li>two</li></ul>");
});

test("legacy markdown drops two-space hard breaks, joining the lines with a space", () => {
  assert.equal(render("First  \nSecond", "legacy"), "<p>First Second</p>");
});

test("legacy markdown lets emphasis span a soft line break", () => {
  assert.equal(render("**first\nsecond**", "legacy"), "<p><strong>first second</strong></p>");
});

test("extended markdown strips HTML comments", () => {
  assert.equal(render("<!-- internal -->\n# Terms\n\nBody text", "extended"), "<h2>Terms</h2><p>Body text</p>");
});

test("extended markdown keeps an indented list continuation inside its item", () => {
  assert.equal(render("- one\n  more\n- two", "extended"), "<ul><li>one more</li><li>two</li></ul>");
});

test("extended markdown renders two-space hard breaks as line breaks", () => {
  assert.equal(render("First  \nSecond", "extended"), "<p>First<br/>Second</p>");
});

test("extended markdown lets emphasis span a soft line break", () => {
  assert.equal(render("**first\nsecond**", "extended"), "<p><strong>first second</strong></p>");
});
