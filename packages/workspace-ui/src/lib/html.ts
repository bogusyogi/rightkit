/** Text made safe to put into HTML, in content or in a quoted attribute. */
export const escapeHtml = (s: string) =>
  s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** The mail body that invites to a meeting: the host's sentences, with the link and code escaped. */
export function meetInviteHtml(
  words: { intro: string; join: string; code: string },
  uri: string | null | undefined,
  code: string | null | undefined,
): string {
  return (
    `<p>${words.intro}</p>` +
    (uri ? `<p>${words.join}: <a href="${escapeHtml(uri)}">${escapeHtml(uri)}</a></p>` : "") +
    (code ? `<p>${words.code}: ${escapeHtml(code)}</p>` : "")
  );
}
