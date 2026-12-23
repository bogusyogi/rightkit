import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  hasSearchOperator,
  SEARCH_TEXT_PREFIXES,
  searchAccountId,
  visibleThreadMatches,
} from "../src/lib/searchRouting";

test("visibleThreadMatches keeps obvious loaded rows available without a DB search", () => {
  const rows = [
    {
      from_name: "Example Co Website",
      subject: "Contact Form: SHIPPING",
      snippet: "New message Example Co",
      participants: ["forms@example.com"],
    },
    {
      from_name: "Google Maps",
      subject: "Your appeal was approved",
      snippet: "Account restrictions have been removed",
      participants: [],
    },
  ];

  assert.deepEqual(visibleThreadMatches(rows, "example"), [rows[0]]);
  assert.deepEqual(visibleThreadMatches(rows, "appeal"), [rows[1]]);
  assert.deepEqual(visibleThreadMatches(rows, "  "), []);
});

test("searchAccountId searches every linked account only for All inboxes", () => {
  assert.equal(searchAccountId("all", "me@example.com", null), null);
  assert.equal(searchAccountId("inbox", "me@example.com", null), "me@example.com");
  assert.equal(searchAccountId("sent", "me@example.com", null), "me@example.com");
  assert.equal(searchAccountId("all", "me@example.com", "Label_123"), "me@example.com");
});

test("a clock time and a reply prefix are text, so meaning search may read them", () => {
  for (const q of ["10:30", "meeting at 10:30", "-10:30", "Re:invoice", "FW:invoice", "fwd:invoice 9:15", "Re:Fwd:invoice", "re:form:x", 'Re:Fwd:"march invoice"', "invoice"]) {
    assert.equal(hasSearchOperator(q), false, q);
  }
});

test("an operator, known or misspelled, sends the search to the keyword path", () => {
  for (const q of ["from:alice", "form:alice", "10:30 from:alice", "-in:trash", "(is:unread)", "{Re:x subject:y}", "re2:x", "10a:30", 'Re:form:"x"', '10:from:"x"']) {
    assert.equal(hasSearchOperator(q), true, q);
  }
});

test("the text prefixes are the ones the search parser of rightkit-mail reads as text", () => {
  const source = readFileSync(new URL("../../../crates/rightkit-mail/src/search/query.rs", import.meta.url), "utf8");
  const list = /fn is_text_prefix\(word: &str\) -> bool \{\s*matches!\(word, ([^)]*)\)\s*\|\| \(!word\.is_empty\(\) && word\.bytes\(\)\.all\(\|b\| b\.is_ascii_digit\(\)\)\)/.exec(source);
  assert.ok(list, "is_text_prefix names its words, and digits, in the form this test reads");
  assert.deepEqual([...list[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]).sort(), [...SEARCH_TEXT_PREFIXES].sort());
});
