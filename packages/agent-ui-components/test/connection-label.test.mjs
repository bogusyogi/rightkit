import { test } from "node:test";
import assert from "node:assert/strict";
import { buildConnectionLabel } from "../dist/lib/appSurfaceProps/shared.js";

const label = (url) => buildConnectionLabel({ url });

test("only a loopback host reads as the local engine", () => {
  assert.equal(buildConnectionLabel(null), "disconnected");
  for (const url of [
    "http://127.0.0.1:4096",
    "http://localhost:4096/api",
    "https://LOCALHOST",
    "http://localhost.:4096",
    "http://[::1]:4096",
    "http://%6Cocalhost:4096",
    "http://ｌｏｃａｌｈｏｓｔ:4096",
  ]) {
    assert.equal(label(url), "local engine", url);
  }
});

test("the host shown is the one fetch would call", () => {
  for (const url of [
    "http://localhost:80@evil.example",
    "http://127.0.0.1:80@evil.example/",
    "http://evil.example\\@localhost/",
    "http://user@evil.example:4096",
    "http://evil%2Eexample",
    "http:evil.example",
  ]) {
    assert.equal(label(url), "evil.example", url);
  }
  assert.equal(label("http://localhost.evil.example"), "localhost.evil.example");
  assert.equal(label("http://bücher.example"), "xn--bcher-kva.example");
});

test("an address that cannot be read is not called local", () => {
  for (const url of ["127.0.0.1:4096", "localhost:4096", "http://localhost:99999", "http://exa mple"]) {
    assert.equal(label(url), "unreadable address", url);
  }
});
