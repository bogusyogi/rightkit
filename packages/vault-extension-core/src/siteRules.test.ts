import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_RELATED_TABLE,
  MAX_RELATED_TABLE_BYTES,
  MAX_SITE_RULE_ENTRIES,
  NO_SITE_RULES,
  disableSite,
  enableSite,
  hostClass,
  optInOrigin,
  parseRelatedTable,
  relatedOrigins,
  siteVerdict,
  withdrawOptIn,
} from "./siteRules.js";

test("site: a public https site is allowed with no rules at all", () => {
  assert.deepEqual(siteVerdict(NO_SITE_RULES, "https://login.example.com/x"), { ok: true });
});

test("site: the owner's off switch refuses the exact host, and enabling it again allows it", () => {
  const off = disableSite(NO_SITE_RULES, "Login.Example.com");
  assert.equal(off.ok, true);
  if (!off.ok) return;
  assert.deepEqual(siteVerdict(off.rules, "https://login.example.com/"), { ok: false, reason: "site_off" });
  assert.deepEqual(siteVerdict(off.rules, "https://example.com/"), { ok: true });
  assert.deepEqual(siteVerdict(enableSite(off.rules, "login.example.com"), "https://login.example.com/"), { ok: true });
});

test("site: disabling is idempotent and bad host names are refused", () => {
  const once = disableSite(NO_SITE_RULES, "example.com");
  assert.ok(once.ok);
  if (!once.ok) return;
  const twice = disableSite(once.rules, "example.com");
  assert.deepEqual(twice, { ok: true, rules: once.rules });
  for (const bad of ["", "exa mple.com", "https://example.com", "example.com/", "-bad.example", "a".repeat(300)]) {
    assert.deepEqual(disableSite(NO_SITE_RULES, bad), { ok: false, reason: "bad_host" }, bad);
  }
});

test("site: the list of off hosts is bounded and a change beyond the bound is refused", () => {
  let rules = NO_SITE_RULES;
  for (let i = 0; i < MAX_SITE_RULE_ENTRIES; i++) {
    const next = disableSite(rules, `site${i}.example.com`);
    assert.ok(next.ok);
    if (next.ok) rules = next.rules;
  }
  assert.deepEqual(disableSite(rules, "one-more.example.com"), { ok: false, reason: "limit" });
});

test("host class: localhost, single-label and private suffixes are not public; the rest are", () => {
  assert.equal(hostClass("localhost"), "localhost");
  assert.equal(hostClass("app.localhost"), "localhost");
  assert.equal(hostClass("nas.local"), "private");
  assert.equal(hostClass("router.lan"), "private");
  assert.equal(hostClass("wiki.corp"), "private");
  assert.equal(hostClass("intranet"), "private");
  assert.equal(hostClass("printer.home.arpa"), "private");
  assert.equal(hostClass("fritz.box"), "private");
  assert.equal(hostClass("nas.localdomain"), "private");
  assert.equal(hostClass("example.com"), "public");
  assert.equal(hostClass("localhost.example.com"), "public");
});

test("localhost and private hosts need the owner's opt-in for the exact origin", () => {
  assert.deepEqual(siteVerdict(NO_SITE_RULES, "https://localhost:8443/"), { ok: false, reason: "localhost_not_opted_in" });
  assert.deepEqual(siteVerdict(NO_SITE_RULES, "https://nas.local/"), { ok: false, reason: "private_not_opted_in" });
  const local = optInOrigin(NO_SITE_RULES, "https://localhost:8443/dev");
  assert.equal(local.ok, true);
  if (!local.ok) return;
  assert.deepEqual(siteVerdict(local.rules, "https://localhost:8443/other"), { ok: true });
  assert.deepEqual(siteVerdict(local.rules, "https://localhost:9443/"), { ok: false, reason: "localhost_not_opted_in" });
  assert.deepEqual(siteVerdict(withdrawOptIn(local.rules, "https://localhost:8443"), "https://localhost:8443/"), {
    ok: false,
    reason: "localhost_not_opted_in",
  });
});

test("opt-in: IP literals, http and public hosts are refused; no opt-in is recorded for them", () => {
  for (const url of ["https://192.168.1.10/", "https://10.0.0.8:8443/", "http://localhost:8080/", "https://[::1]/"]) {
    assert.deepEqual(siteVerdict(NO_SITE_RULES, url), { ok: false, reason: "bad_origin" }, url);
    assert.deepEqual(optInOrigin(NO_SITE_RULES, url), { ok: false, reason: "bad_origin" }, url);
  }
  assert.deepEqual(optInOrigin(NO_SITE_RULES, "https://example.com/"), { ok: false, reason: "public_host" });
});

test("opt-in: the list is bounded and a repeated opt-in is a no-op", () => {
  const once = optInOrigin(NO_SITE_RULES, "https://localhost:8443/");
  assert.ok(once.ok);
  if (!once.ok) return;
  assert.deepEqual(optInOrigin(once.rules, "https://localhost:8443/"), { ok: true, rules: once.rules });
  let rules = NO_SITE_RULES;
  for (let port = 1; port <= MAX_SITE_RULE_ENTRIES; port++) {
    const next = optInOrigin(rules, `https://localhost:${port}/`);
    assert.ok(next.ok);
    if (next.ok) rules = next.rules;
  }
  assert.deepEqual(optInOrigin(rules, "https://localhost:60000/"), { ok: false, reason: "limit" });
});

const GOOD_TABLE = JSON.stringify({
  version: 1,
  groups: [
    { id: "example-login", origins: ["https://login.example.com", "https://account.example.org"] },
    { id: "other", origins: ["https://shop.example.net"] },
  ],
});

test("related table: the shipped built-in table is empty", () => {
  assert.deepEqual(BUILTIN_RELATED_TABLE, { version: 1, groups: [] });
  assert.deepEqual(relatedOrigins(BUILTIN_RELATED_TABLE, "https://login.example.com"), []);
});

test("related table: a well-formed table parses and relates origins in the same group only", () => {
  const parsed = parseRelatedTable(GOOD_TABLE);
  assert.equal(parsed.ok, true);
  if (!parsed.ok) return;
  assert.deepEqual(relatedOrigins(parsed.table, "https://login.example.com"), ["https://account.example.org"]);
  assert.deepEqual(relatedOrigins(parsed.table, "https://shop.example.net"), []);
  assert.deepEqual(relatedOrigins(parsed.table, "https://login.example.com.evil.test"), []);
  assert.deepEqual(relatedOrigins(parsed.table, "https://login.example.com/"), []);
});

test("related table: anything that is not exactly the format is refused as a whole", () => {
  const refused: Array<[string, string]> = [
    ["not json", "malformed"],
    ["[]", "malformed"],
    ["null", "malformed"],
    [JSON.stringify({ version: 1, groups: [], extra: true }), "malformed"],
    [JSON.stringify({ version: 2, groups: [] }), "unsupported_version"],
    [JSON.stringify({ version: "1", groups: [] }), "unsupported_version"],
    [JSON.stringify({ version: 1 }), "malformed"],
    [JSON.stringify({ version: 1, groups: [{ id: "Bad Id", origins: ["https://a.example.com"] }] }), "bad_group_id"],
    [
      JSON.stringify({
        version: 1,
        groups: [
          { id: "g", origins: ["https://a.example.com"] },
          { id: "g", origins: ["https://b.example.com"] },
        ],
      }),
      "bad_group_id",
    ],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: [] }] }), "bad_group"],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: ["http://a.example.com"] }] }), "bad_origin"],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: ["https://a.example.com/"] }] }), "bad_origin"],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: ["https://a.example.com/x"] }] }), "bad_origin"],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: ["https://user@a.example.com"] }] }), "bad_origin"],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: [42] }] }), "bad_origin"],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: ["https://localhost:8443"] }] }), "non_public_origin"],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: ["https://10.0.0.1"] }] }), "bad_origin"],
    [
      JSON.stringify({
        version: 1,
        groups: [
          { id: "g", origins: ["https://a.example.com"] },
          { id: "h", origins: ["https://a.example.com"] },
        ],
      }),
      "ambiguous_origin",
    ],
    [JSON.stringify({ version: 1, groups: [{ id: "g", origins: ["https://a.example.com", "https://a.example.com"] }] }), "ambiguous_origin"],
  ];
  for (const [text, reason] of refused) {
    assert.deepEqual(parseRelatedTable(text), { ok: false, reason }, text);
  }
});

test("related table: a text over the size bound is refused before it is parsed", () => {
  const padding = "x".repeat(MAX_RELATED_TABLE_BYTES);
  assert.deepEqual(parseRelatedTable(`${GOOD_TABLE}${padding}`), { ok: false, reason: "too_large" });
});

test("related table: a prototype-named key is an extra key and refused", () => {
  assert.deepEqual(parseRelatedTable('{"version":1,"groups":[],"__proto__":{}}'), { ok: false, reason: "malformed" });
});
