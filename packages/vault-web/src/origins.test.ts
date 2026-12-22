// The browser's early refusal of saved origins. It refuses what the vault core refuses for the scheme, the characters, the
// userinfo and the authority, and it returns the same normalised origin the core stores.
import { test } from "node:test";
import assert from "node:assert/strict";
import { MAX_ORIGIN_CHARS, parseHttpsOrigins } from "./origins.js";

test("accepts https origins and keeps only scheme, host and port", () => {
  assert.deepEqual(parseHttpsOrigins("https://Example.COM/login?next=/a#top"), { origins: ["https://example.com"], bad: false });
  assert.deepEqual(parseHttpsOrigins("HTTPS://example.com:443"), { origins: ["https://example.com"], bad: false });
  assert.deepEqual(parseHttpsOrigins("https://example.com:8443"), { origins: ["https://example.com:8443"], bad: false });
});

test("skips blank lines and trims each line, so CRLF input parses", () => {
  assert.deepEqual(parseHttpsOrigins("\n  https://a.test \r\n\r\nhttps://b.test\n"), {
    origins: ["https://a.test", "https://b.test"],
    bad: false,
  });
  assert.deepEqual(parseHttpsOrigins(""), { origins: [], bad: false });
});

test("refuses any non-https scheme, including loopback http", () => {
  for (const line of ["http://example.com", "http://localhost:3000", "ftp://example.com", "javascript:alert(1)"]) {
    assert.deepEqual(parseHttpsOrigins(line), { origins: [], bad: true }, line);
  }
});

test("refuses a bare host and a scheme-relative address", () => {
  for (const line of ["example.com", "//example.com", "example.com/login"]) {
    assert.deepEqual(parseHttpsOrigins(line), { origins: [], bad: true }, line);
  }
});

test("refuses userinfo, whichever side of the host it is on", () => {
  for (const line of ["https://example.com@evil.test/", "https://evil.test@example.com/", "https://example.com:443@evil.test"]) {
    assert.deepEqual(parseHttpsOrigins(line), { origins: [], bad: true }, line);
  }
});

test("refuses whitespace inside a line, control characters and backslashes", () => {
  for (const line of ["https://example.com .evil.test", "https://exa\tmple.com", "https://evil.test\\@example.com", "https://example.com\u0007", "https://example.com\u0085"]) {
    assert.deepEqual(parseHttpsOrigins(line), { origins: [], bad: true }, JSON.stringify(line));
  }
});

test("refuses an empty authority", () => {
  for (const line of ["https://", "https:///example.com", "https://?x=1"]) {
    assert.deepEqual(parseHttpsOrigins(line), { origins: [], bad: true }, line);
  }
});

test("refuses a host or port the browser would rewrite before the core sees it", () => {
  for (const line of [
    "https://exam%70le.com", "https://0x7f.1", "https://example.com:", "https://example.com:0443",
    "https://\uff45xample.com", "https://example\u3002com", "https://exam\u00adple.com", "https://B\u00dcCHER.example",
  ]) {
    assert.deepEqual(parseHttpsOrigins(line), { origins: [], bad: true }, JSON.stringify(line));
  }
  assert.deepEqual(parseHttpsOrigins("https://b\u00fccher.example"), { origins: ["https://xn--bcher-kva.example"], bad: false });
});

test("applies the port rule to a non-ASCII host too", () => {
  for (const line of ["https://b\u00fccher.example:0443", "https://b\u00fccher.example:", "https://[::1]:0443"]) {
    assert.deepEqual(parseHttpsOrigins(line), { origins: [], bad: true }, JSON.stringify(line));
  }
});

test("accepts ASCII capitals in a host with non-ASCII letters, as the core does", () => {
  assert.deepEqual(parseHttpsOrigins("https://B\u00fccher.example:8443"), { origins: ["https://xn--bcher-kva.example:8443"], bad: false });
});

test("refuses the whole list when one line is refused", () => {
  assert.deepEqual(parseHttpsOrigins("https://a.test\nhttp://b.test\nhttps://c.test"), { origins: [], bad: true });
});

test("refuses a line over the length ceiling", () => {
  const long = `https://${"a".repeat(MAX_ORIGIN_CHARS)}.test`;
  assert.deepEqual(parseHttpsOrigins(long), { origins: [], bad: true });
});
