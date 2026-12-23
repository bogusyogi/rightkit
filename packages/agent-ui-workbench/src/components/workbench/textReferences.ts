// File-path-shaped tokens and @mentions are only looked for inside plain text
// nodes, so code spans, links and URLs stay inert.
const TEXT_REFERENCE =
  /((?<!\S)(?:\/|[A-Za-z]:\\|\.\.?[\\/])\S+\.\w{1,6}\b|\b[A-Za-z0-9_.-]+\.\w{1,6}\b)|(?<![\w@])@([A-Za-z][A-Za-z0-9_-]{1,63})\b/g;

export type TextReferenceSegment =
  | { kind: "text"; text: string }
  | { kind: "path"; text: string }
  | { kind: "mention"; name: string };

// Splits plain text into text runs, file-path tokens and @mentions.
// Returns undefined when the text holds no reference, so callers keep the plain text.
export function splitTextReferences(value: string): TextReferenceSegment[] | undefined {
  const segments: TextReferenceSegment[] = [];
  let last = 0;
  for (const match of value.matchAll(TEXT_REFERENCE)) {
    if (match.index > last) segments.push({ kind: "text", text: value.slice(last, match.index) });
    if (match[1] != null) segments.push({ kind: "path", text: match[1] });
    else if (match[2] != null) segments.push({ kind: "mention", name: match[2] });
    last = match.index + match[0].length;
  }
  if (segments.length === 0) return undefined;
  if (last < value.length) segments.push({ kind: "text", text: value.slice(last) });
  return segments;
}
