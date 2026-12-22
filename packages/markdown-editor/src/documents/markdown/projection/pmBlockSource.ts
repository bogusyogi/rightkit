/**
 * The authored Markdown of each top-level block, and where it sits in the document now.
 *
 * The editor's own commits keep the live ProseMirror tree, so the range attrs written at projection
 * go out of date with the first edit above a block. ProseMirror reuses the node object of every
 * block it did not touch, so the authored text is recorded per node object instead: an untouched
 * block keeps its exact bytes (escapes, table spacing, trailing spaces), and positions are summed
 * from those texts.
 */
import { Fragment, type Node as ProseMirrorNode, Slice } from "prosemirror-model";
import { type CodeFenceModel, longestFenceRun, parseCodeFenceSource } from "../codeFenceModel.js";
import { pmBlockToMarkdown } from "./pmToMarkdown.js";
import { pmBlockPrefix, recordedBlockSource, recordBlockSource } from "./pmBlockSourceRecord.js";
import { computeCodeFenceSourcePatch } from "./pmSourcePatch.js";

export interface PmBlockSourceRange {
  readonly prefixFrom: number;
  readonly from: number;
  readonly to: number;
}

/**
 * Record the blocks of a freshly projected document, when they add up to its source exactly.
 * `sources` holds the text each block owns: none for a block made from text that the block after it
 * carries as its separator, such as an abbreviation list.
 */
export function recordProjectedBlocks(
  doc: ProseMirrorNode,
  sources: readonly string[],
  source: string,
): void {
  let joined = "";
  doc.forEach((node, _offset, index) => {
    joined += String(node.attrs.prefix ?? "") + (sources[index] ?? "");
  });
  if (joined + String(doc.attrs.trailing ?? "") !== source) return;
  doc.forEach((node, _offset, index) => recordBlockSource(node, sources[index] ?? ""));
}

const rangesByDoc = new WeakMap<ProseMirrorNode, readonly PmBlockSourceRange[]>();

/** Where every top-level block sits in the source this document serializes to. */
export function pmBlockSourceRanges(doc: ProseMirrorNode): readonly PmBlockSourceRange[] {
  const cached = rangesByDoc.get(doc);
  if (cached) return cached;
  const ranges: PmBlockSourceRange[] = [];
  let at = 0;
  doc.forEach((node, _offset, index) => {
    const from = at + pmBlockPrefix(node, index).length;
    const to = from + pmBlockToMarkdown(node).length;
    ranges.push({ prefixFrom: at, from, to });
    at = to;
  });
  rangesByDoc.set(doc, ranges);
  return ranges;
}

/** The current range of `node` when it is a top-level block of `doc`. */
export function pmBlockSourceRange(
  doc: ProseMirrorNode,
  node: ProseMirrorNode,
): PmBlockSourceRange | null {
  for (let index = 0; index < doc.childCount; index++) {
    if (doc.child(index) === node) return pmBlockSourceRanges(doc)[index] ?? null;
  }
  return null;
}

/**
 * After an edit, record the authored text of the blocks it changed, so what the edit did not touch
 * inside them survives too. A block whose text cannot be carried over is left to the serializer.
 */
export function carryBlockSources(before: ProseMirrorNode, after: ProseMirrorNode): void {
  let start = 0;
  const shared = Math.min(before.childCount, after.childCount);
  while (start < shared && before.child(start) === after.child(start)) start++;
  let end = 0;
  while (
    end < shared - start &&
    before.child(before.childCount - 1 - end) === after.child(after.childCount - 1 - end)
  )
    end++;
  const removed = before.childCount - start - end;
  const added = after.childCount - start - end;
  if (removed === added) {
    for (let i = start; i < start + removed; i++) carryOne(before.child(i), after.child(i));
  } else if (removed === 1 && added === 2) {
    carrySplit(before.child(start), after.child(start), after.child(start + 1));
  } else if (removed === 0 && added === 1 && start > 0) {
    // Enter at the end of a block leaves that block alone; the new one has nothing to carry.
  } else if (removed === 2 && added === 1) {
    carryJoin(before.child(start), before.child(start + 1), after.child(start));
  }
}

function carryOne(before: ProseMirrorNode, after: ProseMirrorNode): void {
  if (before === after || recordedBlockSource(after) !== undefined) return;
  const next = carriedSource(before, after);
  if (next !== null) recordBlockSource(after, next);
}

/** The authored text of `before` with the change to `after` made in it, when it can be carried. */
function carriedSource(before: ProseMirrorNode, after: ProseMirrorNode): string | null {
  const kind = after.type.name;
  if (before.type !== after.type || kind === "table" || kind === "raw_block") return null;
  const authored = pmBlockToMarkdown(before);
  if (kind === "code_fence") return patchCodeFence(authored, after);
  return patchAuthored(
    authored,
    pmBlockToMarkdown(before, false),
    pmBlockToMarkdown(after, false),
  );
}

/** A character no document holds, typed into a copy of a block to see where typing would land. */
const PROBE = "\u{F8FFD}";

/** Offset in a block's authored text where text typed at `position` (inside the block) would go. */
export function blockSourceOffset(block: ProseMirrorNode, position: number): number | null {
  if (position < 0 || position > block.content.size) return null;
  const at = block.resolve(position);
  if (!at.parent.inlineContent) return null;
  const probe = block.type.schema.text(PROBE, at.marks());
  const offset = carriedSource(
    block,
    block.replace(position, position, new Slice(Fragment.from(probe), 0, 0)),
  )?.indexOf(PROBE);
  return offset === undefined || offset < 0 ? null : offset;
}

function carrySplit(before: ProseMirrorNode, first: ProseMirrorNode, second: ProseMirrorNode) {
  const authored = pmBlockToMarkdown(before);
  const plain = pmBlockToMarkdown(before, false);
  const head = pmBlockToMarkdown(first, false);
  const tail = pmBlockToMarkdown(second, false);
  if (first.type === before.type && head === plain && !tail) recordBlockSource(first, authored);
  else if (second.type === before.type && tail === plain && !head)
    recordBlockSource(second, authored);
  else if (before.type.name === "paragraph" && head + tail === plain) {
    const cut = alignAuthored(authored, plain)?.[head.length];
    if (cut === undefined) return;
    recordBlockSource(first, authored.slice(0, cut));
    recordBlockSource(second, authored.slice(cut));
  }
}

function carryJoin(first: ProseMirrorNode, second: ProseMirrorNode, after: ProseMirrorNode) {
  if (first.type.name !== "paragraph" || second.type !== first.type || after.type !== first.type)
    return;
  const plain = pmBlockToMarkdown(first, false);
  if (plain + pmBlockToMarkdown(second, false) !== pmBlockToMarkdown(after, false)) return;
  const authored = pmBlockToMarkdown(first);
  const end = alignAuthored(authored, plain)?.[plain.length];
  if (end !== undefined)
    recordBlockSource(after, authored.slice(0, end) + pmBlockToMarkdown(second));
}

/** Apply a content or info-string change to the authored fence; `null` regenerates the fence. */
function patchCodeFence(authored: string, after: ProseMirrorNode): string | null {
  const parsed = parseCodeFenceSource(authored);
  // An empty fence has no content line to patch.
  if (!parsed || !parsed.content) return null;
  const indent = String(after.attrs.contentIndent ?? "");
  if (indent) return patchIndentedCode(authored, parsed, after.textContent, indent);
  const rebased = after.type.create(
    {
      ...after.attrs,
      sourceFrom: 0,
      sourceTo: authored.length,
      prefixFrom: 0,
      prefixTo: 0,
      rawSource: authored,
      rawText: parsed.content,
      contentFrom: parsed.contentFrom,
      contentTo: parsed.contentTo,
      infoFrom: parsed.infoFrom,
      infoTo: parsed.infoTo,
    },
    after.content,
  );
  const edit = computeCodeFenceSourcePatch(rebased);
  return edit ? authored.slice(0, edit.from) + edit.insert + authored.slice(edit.to) : null;
}

/** Code indented along with its fence: the page shows it without the indent, the file keeps it. */
function patchIndentedCode(
  authored: string,
  parsed: CodeFenceModel,
  after: string,
  indent: string,
): string | null {
  if (longestFenceRun(after, parsed.fenceChar) >= parsed.fenceLength) return null;
  const lines = authored.slice(parsed.contentFrom, parsed.contentTo).split("\n");
  const starts: number[] = [];
  let at = parsed.contentFrom;
  for (const line of lines) {
    starts.push(at + (line.startsWith(indent) ? indent.length : 0));
    at += line.length + 1;
  }
  const before = lines
    .map((line) => (line.startsWith(indent) ? line.slice(indent.length) : line))
    .join("\n");
  const edit = trimmedEdit(before, after);
  if (!edit) return null;
  const locate = (offset: number) => {
    const line = before.slice(0, offset).split("\n").length - 1;
    return (starts[line] ?? 0) + offset - (before.lastIndexOf("\n", offset - 1) + 1);
  };
  return (
    authored.slice(0, locate(edit.from)) +
    edit.insert.replace(/\n/g, `\n${indent}`) +
    authored.slice(locate(edit.to))
  );
}

/** Replay the difference between two serializations on the authored text. */
function patchAuthored(authored: string, before: string, after: string): string | null {
  const edit = trimmedEdit(before, after);
  if (!edit) return authored;
  const map = alignAuthored(authored, before);
  const from = map?.[edit.from] ?? RESPELLED;
  const to = map?.[edit.to] ?? RESPELLED;
  if (from === RESPELLED || to === RESPELLED) return null;
  return authored.slice(0, from) + edit.insert + authored.slice(to);
}

/** The one replacement that turns `before` into `after`, never splitting a surrogate pair. */
export function trimmedEdit(
  before: string,
  after: string,
): { from: number; to: number; insert: string } | null {
  if (before === after) return null;
  const shared = Math.min(before.length, after.length);
  let start = 0;
  while (start < shared && before.charCodeAt(start) === after.charCodeAt(start)) start++;
  if (start > 0 && isHighSurrogate(before.charCodeAt(start - 1))) start--;
  let end = 0;
  while (
    end < shared - start &&
    before.charCodeAt(before.length - 1 - end) === after.charCodeAt(after.length - 1 - end)
  )
    end++;
  if (end > 0 && isLowSurrogate(before.charCodeAt(before.length - end))) end--;
  return {
    from: start,
    to: before.length - end,
    insert: after.slice(start, after.length - end),
  };
}

const isHighSurrogate = (code: number) => code >= 0xd800 && code <= 0xdbff;
const isLowSurrogate = (code: number) => code >= 0xdc00 && code <= 0xdfff;

/** An offset inside something the two texts spell differently. */
const RESPELLED = -1;

/** A bare or angle-bracketed address, which the serializer writes as a full link. */
const ADDRESS_LINK = /^\[([^\]\s]+)\]\((?:mailto:|https?:\/\/)?\1\)/;
/** The address of a link, which a reference link leaves to its definition. */
const LINK_ADDRESS = /^\]\((?:\\.|[^\\)])*\)/;

/**
 * For each offset in `plain` (the serializer's spelling), the matching offset in `authored`: just
 * after the character before it. Authored text may carry what the serializer drops: escaping
 * backslashes, entities, extra white space, quote marks on wrapped lines and closing heading marks.
 * `null` when anything else differs.
 */
function alignAuthored(authored: string, plain: string): number[] | null {
  const map = [0];
  let at = 0;
  let index = 0;
  while (index < plain.length) {
    const wanted = plain[index] ?? "";
    const respelled = respelledLink(authored, at, plain, index);
    if (respelled) {
      for (let i = 1; i < respelled.plain; i++) map.push(RESPELLED);
      at += respelled.authored;
      index += respelled.plain;
      map.push(at);
      continue;
    }
    if (wanted === "\\") {
      const run = backslashes(plain, index);
      const from = skipSpace(authored, at, "\\");
      const authoredRun = backslashes(authored, from);
      const width = authoredRun >= run * 2 ? 2 : authoredRun >= run ? 1 : 0;
      if (!width) return null;
      at = from;
      for (let i = 0; i < run; i++) {
        at += width;
        map.push(at);
      }
      index += run;
      continue;
    }
    // The serializer may indent a line or a definition further than its author did.
    if (wanted === " " && authored[at] !== " " && authored[at] !== "\n" && atIndent(plain, index)) {
      map.push(at);
      index++;
      continue;
    }
    at = skipSpace(authored, at, wanted);
    if (authored[at] === "\\" && authored[at + 1] === wanted) at++;
    const entity = authored[at] === "&" ? /^&#?\w+;/.exec(authored.slice(at, at + 32))?.[0] : null;
    if (entity && !plain.startsWith(entity, index)) at += entity.length;
    else if (authored[at] === wanted) at++;
    else if (wanted === " " && authored[at] === "\n")
      at += /^\n[ \t]*(?:>[ \t]?)*/.exec(authored.slice(at, at + 64))?.[0].length ?? 1;
    else return null;
    map.push(at);
    index++;
  }
  const rest = authored.startsWith("#") ? /^[\s#]*$/ : /^\s*$/;
  return rest.test(authored.slice(at)) ? map : null;
}

function skipSpace(text: string, at: number, wanted: string): number {
  let next = at;
  while (next < text.length && text[next] !== wanted && /\s/.test(text[next] ?? "")) {
    if (wanted === " " && text[next] === "\n") break;
    next++;
  }
  return next;
}

/** Lengths of a link spelled one way in the file and another by the serializer. */
function respelledLink(authored: string, at: number, plain: string, index: number) {
  const wanted = plain[index];
  if (wanted === "[" && authored[at] !== "[") {
    const link = ADDRESS_LINK.exec(plain.slice(index));
    if (!link) return null;
    for (const spelling of [`<${link[1]}>`, link[1] ?? ""]) {
      if (authored.startsWith(spelling, at))
        return { authored: spelling.length, plain: link[0].length };
    }
  } else if (wanted === "]" && authored[at] === "]" && authored[at + 1] !== "(") {
    const address = LINK_ADDRESS.exec(plain.slice(index));
    if (!address) return null;
    const id = /^\](?:\[[^\]]*\])?/.exec(authored.slice(at))?.[0] ?? "]";
    return { authored: id.length, plain: address[0].length };
  }
  return null;
}

function atIndent(text: string, index: number): boolean {
  let at = index - 1;
  while (text[at] === " ") at--;
  // A definition's marker is written with its own spacing.
  if (text[at] === ":") at--;
  return text[at] === "\n";
}

function backslashes(text: string, at: number): number {
  let end = at;
  while (text[end] === "\\") end++;
  return end - at;
}
