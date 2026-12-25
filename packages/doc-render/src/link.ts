/** The link policy of every RightKit renderer. No imports: a user of this loads nothing else. */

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
  /** Also admit scheme-less relative references (`a/b`, `./a`, `/a`, `#id`, `?q`); never `//host` or `\\host`. */
  allowRelative?: boolean;
}

const TEL = /^tel:\+?[0-9().\-;,#*]+$/i;

/** Allow only links that can leave the application through an explicit host adapter. */
export function safeLinkHref(href?: string, policy: LinkPolicy = {}): string | undefined {
  if (!href) return undefined;
  const trimmed = href.trim();
  if (!trimmed || hasControlCharacter(trimmed)) return undefined;
  const protocolMatch = trimmed.match(/^([a-z][a-z0-9+.-]*):/i);
  if (!protocolMatch) {
    if (!policy.allowRelative) return undefined;
    if (trimmed.startsWith("//") || trimmed.startsWith("\\") || trimmed.includes("\\") || /[\s<>"'`]/.test(trimmed)) return undefined;
    return trimmed;
  }
  if (policy.allowTel && protocolMatch[1].toLowerCase() === "tel") return TEL.test(trimmed) ? trimmed : undefined;
  const protocol = protocolMatch[1].toLowerCase();
  if (protocol !== "http" && protocol !== "https" && protocol !== "mailto") return undefined;
  if ((protocol === "http" || protocol === "https") && !/^https?:\/\//i.test(trimmed)) return undefined;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === `${protocol}:` ? trimmed : undefined;
  } catch {
    return undefined;
  }
}
