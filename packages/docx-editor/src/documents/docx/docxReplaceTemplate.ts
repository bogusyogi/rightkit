/** Expand a regex replacement template for one match.
 *
 *  `$$` writes a dollar sign, `$&` writes the whole match, and `$1` to `$9` write the capture group
 *  of that number. A group the pattern does not have, and any other `$` sequence, is left as typed,
 *  the same way JavaScript's own replace treats it. Only one digit follows `$`: `$12` is group 1
 *  then the text "2". `groups` is the match's capture list, where index 0 is the whole match. */
export function expandReplacementTemplate(
  template: string,
  groups: readonly (string | undefined)[],
): string {
  return template.replace(/\$(\$|&|[1-9])/g, (token: string, code: string) => {
    if (code === "$") return "$";
    if (code === "&") return groups[0] ?? "";
    const index = Number(code);
    if (index >= groups.length) return token;
    return groups[index] ?? "";
  });
}

/** Capture groups for one match: the regex is re-run anchored to the matched text, so the groups
 *  belong to exactly that match. Returns null when the text does not re-match as a whole, in which
 *  case the caller falls back to the literal template. */
export function matchGroups(
  pattern: string,
  matchCase: boolean,
  matched: string,
): (string | undefined)[] | null {
  let re: RegExp;
  try {
    re = new RegExp(`^(?:${pattern})$`, matchCase ? "u" : "iu");
  } catch {
    return null;
  }
  const found = re.exec(matched);
  return found ? Array.from(found) : null;
}
