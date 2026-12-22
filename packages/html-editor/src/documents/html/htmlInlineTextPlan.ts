/**
 * Inline-text planner for the HTML operation planner set (split out of
 * `htmlOperationPlanner.ts`, code moved verbatim): narrow, sibling-aligned
 * source surgery for block-editor "Done" commits, built on the shared
 * location kernel in `htmlPlanLocations.ts`.
 */
import { isBlockHtmlTag } from "./htmlVisualSanitize.js";
import { decodeHtmlEntities, parseHtmlFragmentForBody } from "./sourceMap.js";
import type { HtmlParseNode } from "./sourceMap.js";
import type { HtmlSourcePatch, HtmlSourceRange } from "./htmlMutationEngine.js";
import {
  htmlTextStyleCss,
  parseHtmlTextStyle,
  type HtmlTextStyleAttrs,
  type HtmlTextStyleProperty,
} from "./htmlTextStyle.js";
import { locationFromNode, patch, type HtmlElementLocation } from "./htmlPlanLocations.js";

// ── Inline text replace (narrow surgery for block-editor Done commits) ───────

/** One authored node inside a fragment, with own range, decoded text, & source-backed children. */
interface InlineSegment {
  /** Range within the fragment string's OWN coordinate space (not yet offset). */
  range: HtmlSourceRange;
  /** Recursive, decoded plain-text content — a conservative sibling-alignment signal. */
  text: string;
  /** Lowercase tag name, or null for a text/comment segment. */
  tagName: string | null;
  /** Where a link or picture points, to tell apart siblings with the same text. */
  target: string | null;
  /** Content-only range for an authored non-void element. */
  innerRange: HtmlSourceRange | null;
  children: InlineSegment[];
  element: HtmlElementLocation | null;
}

/** The editor writes <strong>, <em> and <s>; an authored <b>, <i> or <strike> is the same element to it. */
const sameMeaning = (tag: string): string => ({ b: "strong", i: "em", strike: "s" })[tag] ?? tag;

function plainTextOf(node: HtmlParseNode): string {
  if (node.nodeName === "#text") return decodeHtmlEntities(String(node.value ?? ""));
  if (node.nodeName === "#comment") return "";
  let out = "";
  for (const child of node.childNodes ?? []) out += plainTextOf(child);
  return out;
}

/**
 * Segment a fragment into its ORDERED top-level children, each carrying its own
 * source range (relative to the fragment) and decoded plain-text identity. Returns
 * null when any top-level node lacks concrete source-code location (parser-implied
 * content) — narrow mapping is not safe there, so the caller must fall back.
 */
function segmentsOf(nodes: readonly HtmlParseNode[], html: string): InlineSegment[] | null {
  const segments: InlineSegment[] = [];
  for (const node of nodes) {
    // Rows belong to their table: the parser adds a <tbody> that the author may not have written.
    if (node.tagName === "tbody") {
      const rows = segmentsOf(node.childNodes ?? [], html);
      if (!rows) return null;
      segments.push(...rows);
      continue;
    }
    const loc = node.sourceCodeLocation;
    if (!loc || typeof loc.startOffset !== "number" || typeof loc.endOffset !== "number")
      return null;
    const children = segmentsOf(node.childNodes ?? [], html);
    if (!children) return null;
    segments.push({
      range: { start: loc.startOffset, end: loc.endOffset },
      text: plainTextOf(node),
      tagName: node.tagName ? sameMeaning(String(node.tagName).toLowerCase()) : null,
      target:
        node.attrs?.find((attr) => attr.name === "href" || attr.name === "src")?.value ?? null,
      // An element such as <li> may leave out its end tag. Its content then ends where it ends.
      innerRange:
        typeof loc.startTag?.endOffset === "number"
          ? { start: loc.startTag.endOffset, end: loc.endTag?.startOffset ?? loc.endOffset }
          : null,
      children,
      element: node.tagName ? locationFromNode(html, node) : null,
    });
  }
  return segments;
}

function topLevelSegments(html: string): InlineSegment[] | null {
  let tree: HtmlParseNode;
  try {
    // The content of a table or a row only parses as such inside one.
    const owner = /^\s*<(?:caption|colgroup|thead|tbody|tfoot|tr)\b/i.test(html)
      ? "table"
      : /^\s*<t[dh]\b/i.test(html)
        ? "tr"
        : undefined;
    tree = parseHtmlFragmentForBody(html, owner);
  } catch {
    return null;
  }
  return segmentsOf(tree.childNodes ?? [], html);
}

const STYLE_PROPERTIES: Array<[HtmlTextStyleProperty, string]> = [
  ["fontFamily", "font-family"],
  ["fontSize", "font-size"],
  ["color", "color"],
  ["backgroundColor", "background-color"],
];

function styleDeclarationRanges(style: string) {
  const result = new Map<
    string,
    { whole: HtmlSourceRange; value: HtmlSourceRange; valueText: string }
  >();
  let start = 0;
  while (start < style.length) {
    const semicolon = style.indexOf(";", start);
    const end = semicolon < 0 ? style.length : semicolon + 1;
    const segmentEnd = semicolon < 0 ? style.length : semicolon;
    const colon = style.indexOf(":", start);
    if (colon >= start && colon < segmentEnd) {
      const name = style.slice(start, colon).trim().toLowerCase();
      let valueStart = colon + 1;
      let valueEnd = segmentEnd;
      while (valueStart < valueEnd && /\s/.test(style[valueStart] ?? "")) valueStart++;
      while (valueEnd > valueStart && /\s/.test(style[valueEnd - 1] ?? "")) valueEnd--;
      if (name)
        result.set(name, {
          whole: { start, end },
          value: { start: valueStart, end: valueEnd },
          valueText: style.slice(valueStart, valueEnd),
        });
    }
    if (end <= start) break;
    start = end;
  }
  return result;
}

function patchTextStyle(
  source: string,
  before: InlineSegment,
  after: InlineSegment,
  sourceOffset: number,
  afterHtml: string,
): HtmlSourcePatch[] {
  const beforeElement = before.element;
  const afterElement = after.element;
  if (!beforeElement || !afterElement) return [];
  const beforeStyleRange = beforeElement.attrValues.style;
  const afterStyleRange = afterElement.attrValues.style;
  // Attr-bearing spans stay as source-preserved wrappers in PM; generated text-style marks live
  // beneath them. Missing style on that lossy wrapper is not a user request to clear authored CSS.
  if (
    beforeStyleRange &&
    !afterStyleRange &&
    beforeElement.attrs.some((attribute) => attribute.name !== "style")
  )
    return [];
  const beforeStyle = beforeStyleRange
    ? source.slice(sourceOffset + beforeStyleRange.start, sourceOffset + beforeStyleRange.end)
    : "";
  const afterStyle = afterStyleRange
    ? afterHtml.slice(afterStyleRange.start, afterStyleRange.end)
    : "";
  const beforeAttrs = parseHtmlTextStyle(beforeStyle);
  const afterAttrs = parseHtmlTextStyle(afterStyle);
  if (STYLE_PROPERTIES.every(([property]) => beforeAttrs[property] === afterAttrs[property]))
    return [];
  const afterCss = htmlTextStyleCss(afterAttrs);
  if (!beforeStyleRange) {
    if (!afterCss) return [];
    let insertion = sourceOffset + beforeElement.startTag.end - 1;
    if (source[insertion - 1] === "/") insertion--;
    return [patch({ start: insertion, end: insertion }, "", ` style="${afterCss}"`)];
  }
  const declarations = styleDeclarationRanges(beforeStyle);
  const supportedNames = new Set(STYLE_PROPERTIES.map(([, css]) => css));
  const unsupported = [...declarations.entries()].some(([name]) => !supportedNames.has(name));
  if (!afterCss && !unsupported) {
    const whole = beforeElement.attrs.find((attribute) => attribute.name === "style")?.range;
    if (whole) {
      const range = {
        start: sourceOffset + whole.start,
        end: sourceOffset + whole.end,
      };
      return [patch(range, source.slice(range.start, range.end), "")];
    }
  }
  const patches: HtmlSourcePatch[] = [];
  const additions: Partial<HtmlTextStyleAttrs> = {};
  for (const [property, cssName] of STYLE_PROPERTIES) {
    const declaration = declarations.get(cssName);
    const nextValue = afterAttrs[property];
    if (declaration && nextValue === null) {
      const range = {
        start: sourceOffset + beforeStyleRange.start + declaration.whole.start,
        end: sourceOffset + beforeStyleRange.start + declaration.whole.end,
      };
      patches.push(patch(range, source.slice(range.start, range.end), ""));
    } else if (declaration && nextValue !== null && declaration.valueText !== nextValue) {
      const range = {
        start: sourceOffset + beforeStyleRange.start + declaration.value.start,
        end: sourceOffset + beforeStyleRange.start + declaration.value.end,
      };
      patches.push(patch(range, source.slice(range.start, range.end), nextValue));
    } else if (!declaration && nextValue !== null) additions[property] = nextValue;
  }
  const additionCss = htmlTextStyleCss(additions);
  if (additionCss) {
    const insertion = sourceOffset + beforeStyleRange.end;
    const prefix = beforeStyle.trim() && !beforeStyle.trimEnd().endsWith(";") ? ";" : "";
    patches.push(patch({ start: insertion, end: insertion }, "", `${prefix}${additionCss}`));
  }
  return patches;
}

const elementsIn = (segments: readonly InlineSegment[]): InlineSegment[] =>
  segments.flatMap((segment) =>
    segment.tagName ? [segment, ...elementsIn(segment.children)] : [],
  );

/**
 * Write new markup, giving an element that only moved or was split its authored start tag back. The
 * editor holds no classes, ids or data attributes, so its own output would drop them.
 */
function authoredMarkup(
  source: string,
  sourceOffset: number,
  before: readonly InlineSegment[],
  after: readonly InlineSegment[],
  afterHtml: string,
) {
  const pool = elementsIn(before);
  const used = new Set<InlineSegment>();
  const stillWhole = new Set(elementsIn(after).map((a) => `${a.tagName} ${a.text}`));
  const styleOf = (segment: InlineSegment, html: string, offset: number) => {
    const range = segment.element?.attrValues.style;
    return range ? parseHtmlTextStyle(html.slice(offset + range.start, offset + range.end)) : null;
  };
  const authoredFor = (a: InlineSegment): InlineSegment | undefined => {
    const style = styleOf(a, afterHtml, 0);
    const candidates = pool.filter((b) => {
      if (b.tagName !== a.tagName || b.target !== a.target) return false;
      const was = style && styleOf(b, source, sourceOffset);
      return !style || STYLE_PROPERTIES.every(([property]) => was?.[property] === style[property]);
    });
    const isPart = (b: InlineSegment) =>
      !!a.text.trim() && b.text.includes(a.text) && !stillWhole.has(`${b.tagName} ${b.text}`);
    return (
      candidates.find((b) => !used.has(b) && b.text === a.text) ??
      candidates.find((b) => !used.has(b) && isPart(b)) ??
      candidates.find(isPart)
    );
  };
  const writeOne = (a: InlineSegment): string => {
    const own = afterHtml.slice(a.range.start, a.range.end);
    if (!a.tagName) return own;
    const b = authoredFor(a);
    const again = b && used.has(b);
    if (b) used.add(b);
    if (!a.innerRange)
      return b ? source.slice(sourceOffset + b.range.start, sourceOffset + b.range.end) : own;
    const inner = a.children.map(writeOne).join("");
    const tag = b?.element?.startTag;
    if (!tag)
      return (
        afterHtml.slice(a.range.start, a.innerRange.start) +
        inner +
        afterHtml.slice(a.innerRange.end, a.range.end)
      );
    const start = source.slice(sourceOffset + tag.start, sourceOffset + tag.end);
    // The second half of a split element must not repeat its id.
    const opening = again ? start.replace(/\sid\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/i, "") : start;
    return `${opening}${inner}</${/^<([^\s/>]+)/.exec(start)?.[1] ?? a.tagName}>`;
  };
  return {
    keep(b: InlineSegment, a: InlineSegment) {
      const kept = new Set(elementsIn([a]).map((segment) => `${segment.tagName} ${segment.text}`));
      for (const segment of elementsIn([b]))
        if (segment === b || kept.has(`${segment.tagName} ${segment.text}`)) used.add(segment);
    },
    write: (segments: readonly InlineSegment[]) => segments.map(writeOne).join(""),
  };
}

/**
 * Leave out spacing and comments that sit between blocks. The editor never holds them, so their
 * absence from its output is not a deletion.
 */
function withoutBlockSpacing(segments: readonly InlineSegment[]): readonly InlineSegment[] {
  const quiet = (segment: InlineSegment) => segment.tagName === null && !segment.text.trim();
  const isBlock = (segment: InlineSegment | undefined) =>
    !!segment?.tagName && isBlockHtmlTag(segment.tagName);
  return segments.filter((segment, i) => {
    if (!quiet(segment)) return true;
    let left = i - 1;
    let right = i + 1;
    while (left >= 0 && quiet(segments[left])) left--;
    while (right < segments.length && quiet(segments[right])) right++;
    return !isBlock(segments[left]) && !isBlock(segments[right]);
  });
}

function patchSegments(
  source: string,
  allBefore: readonly InlineSegment[],
  allAfter: readonly InlineSegment[],
  ownerBefore: HtmlSourceRange,
  sourceOffset: number,
  afterHtml: string,
): HtmlSourcePatch[] | null {
  const before = withoutBlockSpacing(allBefore);
  const after = withoutBlockSpacing(allAfter);
  // Exact tag correspondence is safe even when decoded text is equal: output markup may have
  // changed below it (e.g. text -> <strong>text</strong>), while its authored wrapper must stay.
  if (
    before.length === after.length &&
    before.every(
      (b, index) => b.tagName === after[index].tagName && b.target === after[index].target,
    )
  ) {
    const patches: HtmlSourcePatch[] = [];
    for (let i = 0; i < before.length; i++) {
      const next = patchSegment(source, before[i], after[i], sourceOffset, afterHtml);
      if (!next) return null;
      patches.push(...next);
    }
    return patches;
  }

  // Formatting can split a text sibling (<strong>Hello</strong>) without changing several
  // authored inline siblings. Pair elements in order, preferring the same text and link target over
  // a tag that is unique on both sides (its text may legitimately have changed in this Done).
  // Everything between two pairs is replaced, so an element left unpaired loses its attributes.
  const tagCounts = (segments: readonly InlineSegment[]) => {
    const counts = new Map<string, number>();
    for (const segment of segments)
      if (segment.tagName) counts.set(segment.tagName, (counts.get(segment.tagName) ?? 0) + 1);
    return counts;
  };
  const beforeTags = tagCounts(before);
  const afterTags = tagCounts(after);
  const score = (b: InlineSegment, a: InlineSegment) => {
    if (!b.tagName || b.tagName !== a.tagName || b.target !== a.target) return 0;
    if (b.text === a.text) return 2;
    return beforeTags.get(b.tagName) === 1 && afterTags.get(a.tagName) === 1 ? 1 : 0;
  };
  const best = Array.from({ length: before.length + 1 }, () =>
    Array<number>(after.length + 1).fill(0),
  );
  for (let i = before.length - 1; i >= 0; i--)
    for (let j = after.length - 1; j >= 0; j--) {
      const own = score(before[i], after[j]);
      best[i][j] = Math.max(best[i + 1][j], best[i][j + 1], own ? own + best[i + 1][j + 1] : 0);
    }
  const pairs: Array<[number, number]> = [];
  for (let i = 0, j = 0; i < before.length && j < after.length; ) {
    const own = score(before[i], after[j]);
    if (own && own + best[i + 1][j + 1] === best[i][j]) pairs.push([i++, j++]);
    else if (best[i + 1][j] === best[i][j]) i++;
    else j++;
  }

  const authored = authoredMarkup(source, sourceOffset, before, after, afterHtml);
  for (const [i, j] of pairs) authored.keep(before[i], after[j]);

  const patches: HtmlSourcePatch[] = [];
  const patchGap = (
    beforeStart: number,
    beforeEnd: number,
    afterStart: number,
    afterEnd: number,
    insertion: number,
  ): void => {
    const beforeGap = before.slice(beforeStart, beforeEnd);
    const afterGap = after.slice(afterStart, afterEnd);
    if (beforeGap.length === 0 && afterGap.length === 0) return;
    const range = beforeGap.length
      ? {
          start: sourceOffset + beforeGap[0].range.start,
          end: sourceOffset + beforeGap[beforeGap.length - 1].range.end,
        }
      : { start: sourceOffset + insertion, end: sourceOffset + insertion };
    patches.push(patch(range, source.slice(range.start, range.end), authored.write(afterGap)));
  };
  let prevBefore = 0;
  let prevAfter = 0;
  for (const [matchedBefore, matchedAfter] of pairs) {
    const insertion = before[matchedBefore]?.range.start ?? ownerBefore.end;
    patchGap(prevBefore, matchedBefore, prevAfter, matchedAfter, insertion);
    const stable = patchSegment(
      source,
      before[matchedBefore],
      after[matchedAfter],
      sourceOffset,
      afterHtml,
    );
    if (!stable) return null;
    patches.push(...stable);
    prevBefore = matchedBefore + 1;
    prevAfter = matchedAfter + 1;
  }
  const tailInsertion = before.length ? before[before.length - 1].range.end : ownerBefore.end;
  patchGap(prevBefore, before.length, prevAfter, after.length, tailInsertion);
  return patches;
}

function patchSegment(
  source: string,
  before: InlineSegment,
  after: InlineSegment,
  sourceOffset: number,
  afterHtml: string,
): HtmlSourcePatch[] | null {
  if (before.tagName !== after.tagName) return null;
  if (before.tagName && after.tagName && before.innerRange && after.innerRange) {
    // Reconcile content even if decoded text is equal: serialisers can add/remove marks without
    // changing characters. Source tags stay completely untouched.
    const stylePatches = patchTextStyle(source, before, after, sourceOffset, afterHtml);
    const innerPatches = patchSegments(
      source,
      before.children,
      after.children,
      before.innerRange,
      sourceOffset,
      afterHtml,
    );
    return innerPatches ? [...stylePatches, ...innerPatches] : null;
  }
  if (before.text === after.text) return [];
  const start = sourceOffset + before.range.start;
  const was = source.slice(start, sourceOffset + before.range.end);
  const now = afterHtml.slice(after.range.start, after.range.end);
  return [
    before.tagName
      ? patch({ start, end: start + was.length }, was, now)
      : patchText(start, was, now),
  ];
}

/** Replace only the characters that changed, so untouched ones keep their authored spelling (&copy;). */
function patchText(start: number, was: string, now: string): HtmlSourcePatch {
  const units = (html: string) => html.match(/&(?:#x?[\da-f]+|[a-z][\da-z]*);?|[\s\S]/gi) ?? [];
  const a = units(was);
  const b = units(now);
  const same = (x: string, y: string) => x === y || decodeHtmlEntities(x) === decodeHtmlEntities(y);
  let head = 0;
  while (head < a.length && head < b.length && same(a[head], b[head])) head++;
  let tail = 0;
  while (
    tail < a.length - head &&
    tail < b.length - head &&
    same(a[a.length - 1 - tail], b[b.length - 1 - tail])
  )
    tail++;
  const from = start + a.slice(0, head).join("").length;
  const old = a.slice(head, a.length - tail).join("");
  return patch(
    { start: from, end: from + old.length },
    old,
    b.slice(head, b.length - tail).join(""),
  );
}

/**
 * Plan the narrowest patch set for a block-editor "Done" commit: segment the
 * ORIGINAL inner HTML and freshly reserialized inner HTML into source-backed ordered
 * children. Corresponding authored wrappers keep exact start/end-tag bytes while
 * descendant text or markup changes patch their inner content. Unchanged siblings keep
 * exact attributes, quoting, entities, & spacing even when visual output omits them.
 *
 * Returns null when the top-level shape cannot be matched 1:1 (a genuine
 * structural edit — inserted/removed/reordered top-level nodes, or content that
 * failed to parse with concrete locations): the caller must escalate to
 * whole-range fragment regeneration, since narrow mapping is not sound there.
 */
export function planInlineTextReplace(
  source: string,
  innerRange: HtmlSourceRange,
  newInnerHtml: string,
): HtmlSourcePatch[] | null {
  const originalInner = source.slice(innerRange.start, innerRange.end);
  const before = topLevelSegments(originalInner);
  const after = topLevelSegments(newInnerHtml);
  if (!before || !after) return null;
  return patchSegments(source, before, after, innerRange, innerRange.start, newInnerHtml);
}
