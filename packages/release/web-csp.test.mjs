import test from "node:test";
import assert from "node:assert/strict";
import { contentSecurityPolicies, cspPlugin } from "./web-csp.mjs";

const input = (connect) => ({
  directives: { "default-src": "'none'", "connect-src": connect, "trusted-types": "'none'" },
  headerOnly: { "frame-ancestors": "'none'" },
  development: { prepend: { "connect-src": "ws://127.0.0.1:1" }, omit: ["trusted-types"] },
});

test("the three policies come from one list, in its order", () => {
  assert.deepEqual(contentSecurityPolicies(input("https://api.example.test")), {
    meta: "default-src 'none'; connect-src https://api.example.test; trusted-types 'none'",
    header: "default-src 'none'; connect-src https://api.example.test; trusted-types 'none'; frame-ancestors 'none'",
    development: "default-src 'none'; connect-src ws://127.0.0.1:1 https://api.example.test",
  });
});

test("values that would add a directive or leave the tag, and names that are not declared, are refused", () => {
  for (const bad of ["https://a.test; script-src *", 'x" /><script>', "a\nb"]) {
    assert.throws(() => contentSecurityPolicies(input(bad)), /bad value/);
  }
  assert.throws(() => contentSecurityPolicies({ directives: {} }), /no directives/);
  assert.throws(() => contentSecurityPolicies({ ...input("'none'"), headerOnly: { "default-src": "*" } }), /repeats/);
  assert.throws(() => contentSecurityPolicies({ ...input("'none'"), development: { omit: ["trusted-type"] } }), /not in directives/);
});

test("the plugin writes the build policy, or the dev policy on the dev server", () => {
  const { handler } = cspPlugin({ meta: "M", development: "D" }).transformIndexHtml;
  const tagged = (policy) => `<head>\n    <meta http-equiv="Content-Security-Policy" content="${policy}" /></head>`;
  assert.equal(handler("<head></head>", {}), tagged("M"));
  assert.equal(handler("<head></head>", { server: {} }), tagged("D"));
  assert.throws(() => handler("<html></html>", {}), /no <head>/);
});
