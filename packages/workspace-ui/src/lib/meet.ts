/** Accept a raw code ("abc-defg-hij"), a full URL, or a code with spaces. */
export function meetUrlFromCode(input: string): string | null {
  const s = input.trim();
  if (!s) return null;
  if (/^https?:\/\//i.test(s)) return s;
  const code = s.replace(/^meet\.google\.com\//i, "").replace(/\s+/g, "");
  if (!/^[a-z0-9-]{3,}$/i.test(code)) return null;
  return `https://meet.google.com/${code}`;
}
