import test from "node:test";
import assert from "node:assert/strict";
import { contentSecurityPolicies, cspPlugin, strictStaticPolicy } from "./web-csp.mjs";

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

test("the strict preset writes the policies and headers of a static app from its own origins", () => {
  const { policies, headers } = strictStaticPolicy({
    connect: ["https://api.example.test"],
    devConnect: "ws://127.0.0.1:1",
    allowSelf: ["clipboard-read", "clipboard-write"],
    comment: "made by the build",
  });
  const shared = "default-src 'none'; base-uri 'none'; object-src 'none'; form-action 'none'; script-src 'self' 'wasm-unsafe-eval'; ";
  const rest = "worker-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; manifest-src 'self'";
  const meta = `${shared}connect-src https://api.example.test; ${rest}; require-trusted-types-for 'script'; trusted-types 'none'`;
  assert.deepEqual(policies, {
    meta,
    header: `${meta}; frame-ancestors 'none'`,
    development: `${shared}connect-src ws://127.0.0.1:1 https://api.example.test; ${rest}`,
  });
  assert.equal(headers.comment, "made by the build");
  assert.deepEqual(headers.rules.map((rule) => rule.path), ["/*", "/assets/*"]);
  assert.deepEqual(Object.entries(headers.rules[0].headers), [
    ["Content-Security-Policy", policies.header],
    ["Strict-Transport-Security", "max-age=63072000; includeSubDomains"],
    ["Referrer-Policy", "no-referrer"],
    ["X-Content-Type-Options", "nosniff"],
    ["X-Frame-Options", "DENY"],
    ["Cross-Origin-Opener-Policy", "same-origin"],
    ["Cross-Origin-Embedder-Policy", "require-corp"],
    ["Cross-Origin-Resource-Policy", "same-origin"],
    ["Permissions-Policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=(), clipboard-read=(self), clipboard-write=(self)"],
    ["Cache-Control", "no-cache"],
  ]);
  assert.deepEqual(headers.rules[1].headers, { "Cache-Control": "public, max-age=31536000, immutable" });
});

test("the strict preset with no origin allows no network, and refuses a value that would add a source", () => {
  assert.match(strictStaticPolicy({ connect: [""], comment: "c" }).policies.meta, /connect-src 'none';/);
  assert.throws(() => strictStaticPolicy({ connect: ["https://a.test *"], comment: "c" }), /bad connect origin/);
});
