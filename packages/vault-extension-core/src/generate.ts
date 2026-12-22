// Reads a page's password requirements into a typed policy the vault's SitePolicy understands: the passwordrules attribute
// (the Apple format: minlength, maxlength, required, allowed) and the minlength and maxlength attributes of the field.
// The pattern attribute is deliberately NOT read: a regular expression from a page is never parsed or run here. Pure: no
// random generation happens in this module; it only decides what a generated secret must satisfy.

// The vault's SitePolicy fields, by name.
export interface SitePolicy {
  min_length: number;
  max_length: number;
  allowed_symbols: string;
  require_lower: boolean;
  require_upper: boolean;
  require_digits: boolean;
  require_symbols: boolean;
}

// The attributes of one field, as the reader read them: the raw attribute text, or null when absent.
export interface PolicyField {
  minlength: string | null;
  maxlength: string | null;
  passwordrules: string | null;
}

export type PolicyVerdict = { ok: true; policy: SitePolicy } | { ok: false; reason: string };

// The printable ASCII characters that are neither letters nor digits nor space.
export const ASCII_SYMBOLS = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";

export const DEFAULT_MIN_LENGTH = 16;
export const DEFAULT_MAX_LENGTH = 64;
// The largest length any rule may name. Larger numbers are refused, never clamped.
export const MAX_LENGTH_CEILING = 1024;
// A passwordrules attribute longer than this is refused whole: it is not read in part.
export const MAX_RULES_CHARS = 1024;

interface ParsedRules {
  minlength: number | null;
  maxlength: number | null;
  lower: boolean;
  upper: boolean;
  digits: boolean;
  symbols: boolean;
  allowed: Set<string> | null;
  requiredSymbols: Set<string>;
}

type Limit = { ok: true; value: number | null } | { ok: false };

// A whole number from 0 to MAX_LENGTH_CEILING, or absent. Anything else is malformed.
function limitOf(raw: string | null): Limit {
  if (raw === null) return { ok: true, value: null };
  const text = raw.trim();
  if (!/^\d{1,4}$/.test(text)) return { ok: false };
  const value = Number(text);
  if (value > MAX_LENGTH_CEILING) return { ok: false };
  return { ok: true, value };
}

function isAsciiSymbol(ch: string): boolean {
  return ASCII_SYMBOLS.includes(ch);
}

// Reads one passwordrules attribute. Unknown keys and unknown values are ignored, as a browser would ignore them; a
// malformed length is not.
function parseRules(text: string): { ok: true; rules: ParsedRules } | { ok: false; reason: string } {
  if (text.length > MAX_RULES_CHARS) return { ok: false, reason: "rules_too_long" };
  const rules: ParsedRules = {
    minlength: null,
    maxlength: null,
    lower: false,
    upper: false,
    digits: false,
    symbols: false,
    allowed: null,
    requiredSymbols: new Set<string>(),
  };
  for (const piece of text.split(";")) {
    const trimmed = piece.trim();
    const colon = trimmed.indexOf(":");
    if (colon < 0) continue;
    const key = trimmed.slice(0, colon).trim().toLowerCase();
    const value = trimmed.slice(colon + 1).trim();
    if (key === "minlength" || key === "maxlength") {
      const limit = limitOf(value);
      if (!limit.ok) return { ok: false, reason: "bad_rules" };
      if (key === "minlength") rules.minlength = limit.value;
      else rules.maxlength = limit.value;
    } else if (key === "required") {
      if (value.startsWith("[") && value.endsWith("]")) {
        for (const ch of value.slice(1, -1)) {
          if (/[a-z]/.test(ch)) rules.lower = true;
          else if (/[A-Z]/.test(ch)) rules.upper = true;
          else if (/[0-9]/.test(ch)) rules.digits = true;
          else if (isAsciiSymbol(ch)) {
            rules.symbols = true;
            rules.requiredSymbols.add(ch);
          }
        }
      } else if (value === "lower") rules.lower = true;
      else if (value === "upper") rules.upper = true;
      else if (value === "digit") rules.digits = true;
      else if (value === "special") rules.symbols = true;
    } else if (key === "allowed") {
      // Only the two forms this reader understands count; any other value is ignored, not read as "nothing allowed".
      if (value === "ascii-printable") {
        rules.allowed = new Set<string>(ASCII_SYMBOLS.split(""));
      } else if (value.startsWith("[") && value.endsWith("]")) {
        const allowed = rules.allowed ?? new Set<string>();
        for (const ch of value.slice(1, -1)) {
          if (isAsciiSymbol(ch)) allowed.add(ch);
        }
        rules.allowed = allowed;
      }
    }
  }
  return { ok: true, rules };
}

// Builds the policy for a field. With a passwordrules attribute, the requirements are exactly what it lists; without one,
// the defaults are lower, upper and digits required and no symbol required. Length limits take the stricter of the field
// and the rules. Refused when a limit is malformed, when the limits conflict, or when a symbol is required but none may be
// used.
export function policyFor(field: PolicyField): PolicyVerdict {
  const fieldMin = limitOf(field.minlength);
  const fieldMax = limitOf(field.maxlength);
  if (!fieldMin.ok || !fieldMax.ok) return { ok: false, reason: "bad_length" };

  let rules: ParsedRules | null = null;
  if (field.passwordrules !== null) {
    const parsed = parseRules(field.passwordrules);
    if (!parsed.ok) return { ok: false, reason: parsed.reason };
    rules = parsed.rules;
  }

  const minimums = [fieldMin.value, rules?.minlength ?? null].filter((v): v is number => v !== null);
  const maximums = [fieldMax.value, rules?.maxlength ?? null].filter((v): v is number => v !== null);
  const min = Math.max(1, minimums.length > 0 ? Math.max(...minimums) : DEFAULT_MIN_LENGTH);
  const max = maximums.length > 0 ? Math.min(...maximums) : Math.max(DEFAULT_MAX_LENGTH, min);
  if (max < min || max < 1) return { ok: false, reason: "conflicting_limits" };

  const requiredSymbols = rules ? [...rules.requiredSymbols] : [];
  const allowedFromRules: Set<string> | null = rules ? rules.allowed : null;
  const allowedSet = new Set<string>(allowedFromRules !== null ? [...allowedFromRules] : ASCII_SYMBOLS.split(""));
  for (const ch of requiredSymbols) allowedSet.add(ch);
  const allowedSymbols = ASCII_SYMBOLS.split("")
    .filter((ch) => allowedSet.has(ch))
    .join("");

  const policy: SitePolicy = {
    min_length: min,
    max_length: max,
    allowed_symbols: allowedSymbols,
    require_lower: rules ? rules.lower : true,
    require_upper: rules ? rules.upper : true,
    require_digits: rules ? rules.digits : true,
    require_symbols: rules ? rules.symbols : false,
  };
  if (policy.require_symbols && policy.allowed_symbols === "") return { ok: false, reason: "no_symbols_allowed" };
  return { ok: true, policy };
}
