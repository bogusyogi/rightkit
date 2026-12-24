import { test } from "node:test";
import assert from "node:assert/strict";
import { safeLinkHref } from "@rightkit/agent-ui-web/markdownSecurity";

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
