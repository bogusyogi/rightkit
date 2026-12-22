import assert from "node:assert/strict";
import test from "node:test";
import { ASCII_SYMBOLS, DEFAULT_MAX_LENGTH, DEFAULT_MIN_LENGTH, MAX_RULES_CHARS, policyFor } from "./generate.js";

const NONE = { minlength: null, maxlength: null, passwordrules: null };

test("policy: a page with no attributes gets the defaults", () => {
  const verdict = policyFor(NONE);
  assert.deepEqual(verdict, {
    ok: true,
    policy: {
      min_length: DEFAULT_MIN_LENGTH,
      max_length: DEFAULT_MAX_LENGTH,
      allowed_symbols: ASCII_SYMBOLS,
      require_lower: true,
      require_upper: true,
      require_digits: true,
      require_symbols: false,
    },
  });
});

test("policy: the Apple passwordrules format maps to the SitePolicy fields", () => {
  const verdict = policyFor({
    minlength: null,
    maxlength: null,
    passwordrules: "minlength: 20; maxlength: 30; required: lower; required: upper; required: digit; required: special; allowed: ascii-printable;",
  });
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(verdict.policy, {
    min_length: 20,
    max_length: 30,
    allowed_symbols: ASCII_SYMBOLS,
    require_lower: true,
    require_upper: true,
    require_digits: true,
    require_symbols: true,
  });
  assert.deepEqual(Object.keys(verdict.policy).sort(), [
    "allowed_symbols",
    "max_length",
    "min_length",
    "require_digits",
    "require_lower",
    "require_symbols",
    "require_upper",
  ]);
});

test("policy: a bracketed required and allowed list sets the symbols and only what it lists is required", () => {
  const verdict = policyFor({ minlength: null, maxlength: null, passwordrules: "required: [-_!]; allowed: [-_!]" });
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.equal(verdict.policy.allowed_symbols, "!-_");
  assert.equal(verdict.policy.require_symbols, true);
  assert.equal(verdict.policy.require_lower, false);
  assert.equal(verdict.policy.require_upper, false);
  assert.equal(verdict.policy.require_digits, false);
});

test("policy: field attributes alone set the length limits, and the stricter of field and rules wins", () => {
  const plain = policyFor({ minlength: "12", maxlength: "20", passwordrules: null });
  assert.deepEqual(plain, {
    ok: true,
    policy: {
      min_length: 12,
      max_length: 20,
      allowed_symbols: ASCII_SYMBOLS,
      require_lower: true,
      require_upper: true,
      require_digits: true,
      require_symbols: false,
    },
  });
  const merged = policyFor({ minlength: "10", maxlength: "24", passwordrules: "minlength: 20; maxlength: 30" });
  assert.equal(merged.ok && merged.policy.min_length, 20);
  assert.equal(merged.ok && merged.policy.max_length, 24);
});

test("policy: a maximum below the minimum is refused as conflicting, never repaired", () => {
  assert.deepEqual(policyFor({ minlength: "12", maxlength: "8", passwordrules: null }), { ok: false, reason: "conflicting_limits" });
});

test("policy: a length above the default maximum raises the maximum, not past the ceiling", () => {
  const verdict = policyFor({ minlength: "100", maxlength: null, passwordrules: null });
  assert.equal(verdict.ok && verdict.policy.max_length, 100);
  assert.equal(policyFor({ minlength: "1024", maxlength: null, passwordrules: null }).ok, true);
  assert.deepEqual(policyFor({ minlength: "1025", maxlength: null, passwordrules: null }), { ok: false, reason: "bad_length" });
});

test("policy: a zero minimum reads as the smallest usable minimum", () => {
  const verdict = policyFor({ minlength: "0", maxlength: null, passwordrules: null });
  assert.equal(verdict.ok && verdict.policy.min_length, 1);
});

test("policy: malformed lengths are refused, not guessed", () => {
  for (const bad of ["abc", "-1", "1.5", "", " 9x", "99999"]) {
    assert.deepEqual(policyFor({ minlength: bad, maxlength: null, passwordrules: null }), { ok: false, reason: "bad_length" }, bad);
  }
  assert.deepEqual(policyFor({ minlength: null, maxlength: "x", passwordrules: null }), { ok: false, reason: "bad_length" });
  assert.deepEqual(policyFor({ minlength: null, maxlength: null, passwordrules: "minlength: many" }), {
    ok: false,
    reason: "bad_rules",
  });
});

test("policy: a passwordrules attribute over the size bound is refused whole", () => {
  const long = `required: digit; ${"x".repeat(MAX_RULES_CHARS)}`;
  assert.deepEqual(policyFor({ minlength: null, maxlength: null, passwordrules: long }), { ok: false, reason: "rules_too_long" });
});

test("policy: unknown rules and unsupported allowed sets are ignored, not read as nothing allowed", () => {
  const verdict = policyFor({ minlength: null, maxlength: null, passwordrules: "frobnicate: yes; required: digit; allowed: unicode" });
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.equal(verdict.policy.allowed_symbols, ASCII_SYMBOLS);
  assert.equal(verdict.policy.require_digits, true);
  assert.equal(verdict.policy.require_lower, false);
});

test("policy: a symbol that must be used needs at least one symbol allowed", () => {
  assert.deepEqual(policyFor({ minlength: null, maxlength: null, passwordrules: "required: special; allowed: [abc]" }), {
    ok: false,
    reason: "no_symbols_allowed",
  });
});

test("policy: the printable symbol set has 32 characters, none alphanumeric or space", () => {
  assert.equal(ASCII_SYMBOLS.length, 32);
  assert.equal(/[A-Za-z0-9 ]/.test(ASCII_SYMBOLS), false);
});
