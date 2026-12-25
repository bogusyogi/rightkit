/**
 * The link policy of every RightKit renderer; `@rightkit/doc-render` takes it from here. No imports: a user
 * of this loads nothing else.
 */

export function hasControlCharacter(value: string): boolean {
  for (const char of value) {
    const code = char.charCodeAt(0);
    if (code <= 31 || code === 127) return true;
  }
  return false;
}

/** Host-enabled additions to the link policy. Both default to off. */
export interface LinkPolicy {
  /** Also admit `tel:` links made only of digits and `+ ( ) . - ; , # *`. */
  allowTel?: boolean;
  /** Also admit scheme-less relative references (`a/b`, `./a`, `/a`, `#id`, `?q`); never another host. */
  allowRelative?: boolean;
}

const TEL = /^tel:\+?[0-9().\-;,#*]+$/i;
const SCHEME = /^([a-z][a-z0-9+.-]*):/i;

/** Every named HTML entity that stands for an ASCII character; none stands for a letter or digit. */
const NAMED = new Map(
  Object.entries({
    tab: "\t", newline: "\n", excl: "!", quot: "\"", num: "#", dollar: "$", percnt: "%", amp: "&",
    apos: "'", lpar: "(", rpar: ")", ast: "*", midast: "*", plus: "+", comma: ",", period: ".",
    sol: "/", colon: ":", semi: ";", lt: "<", equals: "=", gt: ">", quest: "?", commat: "@",
    lsqb: "[", lbrack: "[", bsol: "\\", rsqb: "]", rbrack: "]", hat: "^", lowbar: "_",
    underbar: "_", grave: "`", diacriticalgrave: "`", lcub: "{", lbrace: "{", verbar: "|",
    vert: "|", verticalline: "|", rcub: "}", rbrace: "}", nbsp: "\u00a0",
  }),
);

function decodeOnce(value: string): string {
  return value.replace(/&(?:#x([0-9a-f]+);?|#([0-9]+);?|([a-z]+);)/gi, (whole, hex, decimal, name) => {
    if (name) return NAMED.get(name.toLowerCase()) ?? whole;
    const code = Number.parseInt(hex ?? decimal, hex ? 16 : 10);
    return code <= 0x10ffff ? String.fromCodePoint(code) : whole;
  });
}

/** What a browser could end up reading: entities decoded, control characters and whitespace gone. */
function asRead(value: string): string {
  let out = value;
  for (let round = 0; round < 3; round++) {
    const next = decodeOnce(out);
    if (next === out) break;
    out = next;
  }
  return out.replace(/[\u0000-\u0020\u007f-\u009f\s]/g, "");
}

/** Allow only links that can leave the application through an explicit host adapter. */
export function safeLinkHref(href?: string, policy: LinkPolicy = {}): string | undefined {
  if (!href) return undefined;
  const trimmed = href.trim();
  if (!trimmed || hasControlCharacter(trimmed)) return undefined;
  const probe = asRead(trimmed);
  const protocol = probe.match(SCHEME)?.[1].toLowerCase();
  // An address that has its scheme only once decoded is refused.
  if (protocol !== trimmed.match(SCHEME)?.[1].toLowerCase()) return undefined;
  if (!protocol) {
    if (!policy.allowRelative) return undefined;
    if (/[:&]/.test(probe.split(/[/?#]/, 1)[0])) return undefined;
    if (probe.startsWith("//") || probe.includes("\\") || /[<>`]/.test(probe) || /\s/.test(trimmed)) return undefined;
    return trimmed.replace(/"/g, "%22").replace(/'/g, "%27");
  }
  if (policy.allowTel && protocol === "tel") return TEL.test(trimmed) ? trimmed : undefined;
  if (protocol !== "http" && protocol !== "https" && protocol !== "mailto") return undefined;
  if ((protocol === "http" || protocol === "https") && !/^https?:\/\//i.test(trimmed)) return undefined;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === `${protocol}:` ? trimmed : undefined;
  } catch {
    return undefined;
  }
}
