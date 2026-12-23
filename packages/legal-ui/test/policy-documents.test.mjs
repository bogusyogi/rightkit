import { test } from "node:test";
import assert from "node:assert/strict";
import { policyGateDocuments } from "../dist/policyDocuments.js";

test("rendered default policies become inline markdown gate documents", () => {
  const docs = policyGateDocuments([{ title: "App Terms", content: "# Terms\n" }]);
  assert.deepEqual(docs, [{ title: "App Terms", content: "# Terms\n", contentFormat: "markdown" }]);
});

test("a document gets a url only when one is supplied for its title", () => {
  const docs = policyGateDocuments(
    [{ title: "A", content: "a" }, { title: "B", content: "b" }],
    { A: "https://example.app/a/" },
  );
  assert.equal(docs[0].url, "https://example.app/a/");
  assert.equal(Object.hasOwn(docs[1], "url"), false);
});
