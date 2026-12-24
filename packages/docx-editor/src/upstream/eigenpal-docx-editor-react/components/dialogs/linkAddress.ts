const EMAIL = /^[^\s@/:?#]+@[^\s@/:?#]+\.[^\s@/:?#]+(?:\?\S*)?$/;
/** Addresses that are complete as typed: web, FTP, mail, phone, and a bookmark in this document. */
const COMPLETE = /^(?:(?:https?|ftp):\/\/|mailto:|tel:|#)/i;

/**
 * Whether a typed address can be a link: a web, FTP, mail or phone address, or `#bookmark`.
 */
export function isValidUrl(url: string): boolean {
  const trimmed = url.trim();
  if (/^(?:mailto:|tel:|ftp:\/\/|#)/i.test(trimmed)) return /^(?:[a-z]+:(?:\/\/)?|#)\S/i.test(trimmed);
  if (!trimmed || (/^[a-z][a-z\d+.-]*:\/\//i.test(trimmed) && !COMPLETE.test(trimmed))) return false;
  try {
    const { protocol } = new URL(normalizeUrl(trimmed));
    return protocol === 'http:' || protocol === 'https:' || protocol === 'mailto:';
  } catch {
    return false;
  }
}

/**
 * Complete a typed address: `mailto:` before an e-mail address, `https://` before a bare host.
 */
export function normalizeUrl(url: string): string {
  const trimmed = url.trim();
  if (!trimmed || COMPLETE.test(trimmed)) return trimmed;
  return `${EMAIL.test(trimmed) ? 'mailto:' : 'https://'}${trimmed}`;
}
