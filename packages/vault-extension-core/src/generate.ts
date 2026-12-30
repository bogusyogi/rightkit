// A page's password requirements as the vault's SitePolicy, read by the core from the passwordrules, minlength and
// maxlength attributes. The pattern attribute is deliberately NOT read.
import { core } from "./loader.js";

export interface SitePolicy {
  min_length: number;
  max_length: number;
  allowed_symbols: string;
  require_lower: boolean;
  require_upper: boolean;
  require_digits: boolean;
  require_symbols: boolean;
}

// The attributes of one field, as the reader read them.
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
export const MAX_LENGTH_CEILING = 1024;
export const MAX_RULES_CHARS = 1024;

export function policyFor(field: PolicyField): PolicyVerdict {
  return core.policy_for(field) as PolicyVerdict;
}
