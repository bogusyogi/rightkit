import { test } from "node:test";
import assert from "node:assert/strict";
import { safeImageHref, safeLinkHref } from "@rightkit/agent-ui-web/markdownSecurity";

test("safeLinkHref keeps web and mail links", () => {
  assert.equal(safeLinkHref(" https://example.com/a "), "https://example.com/a");
  assert.equal(safeLinkHref("http://example.com"), "http://example.com");
  assert.equal(safeLinkHref("mailto:a@example.com"), "mailto:a@example.com");
});

test("safeLinkHref refuses other links", () => {
  for (const href of ["javascript:alert(1)", "data:text/html,x", "https:example.com", "/relative", "https://a\u0001b", ""]) {
    assert.equal(safeLinkHref(href), undefined, href);
  }
});

test("an address is judged as a browser would read it", () => {
  for (const href of [
    "&#106;avascript:alert(1)",
    "&#x6A;avascript:alert(1)",
    "&#106avascript:alert(1)",
    "javascript&#58;alert(1)",
    "javascript&colon;alert(1)",
    "javascript&amp;colon;alert(1)",
    "java&Tab;script:alert(1)",
    "ht&#116;ps://example.com",
    "&sol;&sol;example.com",
    "&bsol;&bsol;example.com",
    "&#106javascript",
    "&unknown;/x",
    "a:b",
  ]) {
    assert.equal(safeLinkHref(href, { allowRelative: true }), undefined, href);
  }
});

test("ordinary relative links stay, with quotes encoded", () => {
  for (const [href, expected] of [
    ["#what's-new", "#what%27s-new"],
    ["Q&A.md", "Q&A.md"],
    ["R&D/x.md", "R&D/x.md"],
    ['docs/the "big" one.md'.replaceAll(" ", "-"), "docs/the-%22big%22-one.md"],
    ["docs/a:b.md", "docs/a:b.md"],
    ["?q=a:b&n=1", "?q=a:b&n=1"],
    ["../README.md#top", "../README.md#top"],
  ]) {
    assert.equal(safeLinkHref(href, { allowRelative: true }), expected, href);
  }
  assert.equal(safeLinkHref("https://example.com/?a=1&amp;b=2"), "https://example.com/?a=1&amp;b=2");
});

test("images follow the same rule", () => {
  for (const href of ["images/a.png", "Q&A.png", "R&D/x.png", "my picture.png", "https://example.com/a.png"]) {
    assert.equal(safeImageHref(href), href, href);
  }
  assert.equal(safeImageHref("it's.png"), "it%27s.png");
  for (const href of [
    "data:image/svg+xml,x",
    "&#106;avascript:alert(1)",
    "javascript&#58;alert(1)",
    "javascript&colon;alert(1)",
    "//example.com/a.png",
    "/\\example.com/a.png",
    "&sol;&sol;example.com/a.png",
  ]) {
    assert.equal(safeImageHref(href), undefined, href);
  }
});
