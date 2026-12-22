/** Source patch for a change inside one fenced code block. */
import type { Node as ProseMirrorNode } from "prosemirror-model";
import type { MarkdownTextEdit } from "../core/types.js";
import { codeFenceInfoString, longestFenceRun, parseCodeFenceSource } from "../codeFenceModel.js";

/**
 * Range fields attached to a PM block per the v2 schema.
 */
export interface PmBlockRangeAttrs {
  readonly sourceFrom: number;
  readonly sourceTo: number;
  readonly prefixFrom: number;
  readonly prefixTo: number;
}

/**
 * Read the v2 range attrs from a PM block. Returns `null` when the
 * node does not carry the v2 attrs.
 */
export function readPmBlockRangeAttrs(node: ProseMirrorNode): PmBlockRangeAttrs | null {
  if (typeof node.attrs.sourceFrom !== "number") return null;
  if (typeof node.attrs.sourceTo !== "number") return null;
  if (typeof node.attrs.prefixFrom !== "number") return null;
  if (typeof node.attrs.prefixTo !== "number") return null;
  if (node.attrs.sourceFrom < 0 || node.attrs.sourceTo < 0) return null;
  return {
    sourceFrom: node.attrs.sourceFrom,
    sourceTo: node.attrs.sourceTo,
    prefixFrom: node.attrs.prefixFrom,
    prefixTo: node.attrs.prefixTo,
  };
}

/**
 * Code-fence fast path (contract 14 §5.2.1): a transaction inside one
 * `code_fence` content region must not serialize the whole fence to discover a
 * one-character change. This maps the changed content directly through the
 * node's `contentFrom`/`contentTo` provenance.
 *
 * - Content-only edits → one narrowed edit over the content range.
 * - Info-string (language/meta) edits → one edit over the info range.
 * - Fence-safety or malformed-mapping cases → `null` (caller falls back to the
 *   whole-fence regeneration).
 */
export function computeCodeFenceSourcePatch(node: ProseMirrorNode): MarkdownTextEdit | null {
  const range = readPmBlockRangeAttrs(node);
  if (!range) return null;
  // Markdown strips per-line fence indentation from PM text. Those source prefixes cannot map
  // safely through direct offsets, so bounded whole-fence regeneration owns these edits.
  if (String(node.attrs.contentIndent ?? "")) return null;

  // The fast path is O(changed-range), not O(block-size): content/info ranges are
  // stored as node attrs from projection, so we never parse or serialize the whole
  // fence to discover a one-character edit (contract 14 §5.2.1).
  const contentFrom = Number(node.attrs.contentFrom ?? -1);
  const contentTo = Number(node.attrs.contentTo ?? -1);
  const infoFrom = Number(node.attrs.infoFrom ?? -1);
  const infoTo = Number(node.attrs.infoTo ?? -1);
  if (
    !Number.isInteger(contentFrom) ||
    !Number.isInteger(contentTo) ||
    contentFrom < 0 ||
    contentTo < contentFrom
  ) {
    return null;
  }

  const newContent = node.textContent;
  const oldContent = String(node.attrs.rawText ?? "");

  // Content edit only: narrow the content range by common prefix/suffix. This is
  // the per-keystroke hot path — O(changed-range), never parses the whole fence.
  if (newContent !== oldContent) {
    // Compute changed range first — O(changed-range) prefix/suffix scan, no whole-fence parsing.
    let start = 0;
    while (
      start < oldContent.length &&
      start < newContent.length &&
      oldContent[start] === newContent[start]
    )
      start++;
    let end = 0;
    while (
      end < oldContent.length - start &&
      end < newContent.length - start &&
      oldContent[oldContent.length - 1 - end] === newContent[newContent.length - 1 - end]
    )
      end++;
    const fenceChar = String(node.attrs.fenceChar ?? "`");
    const fenceLength = Math.max(Number(node.attrs.fenceLength ?? 3), 3);
    // Fence safety: O(changed-range) — only scan changed line(s) ± fenceLength window.
    // Widening to a longer fence is deferred to the bounded whole-fence fallback (return null).
    // Expanding to line boundaries + fenceLength catches merged runs like "``" + "`" → "```".
    const changedStart = start;
    const changedEnd = newContent.length - end;
    const lineStart = newContent.lastIndexOf("\n", changedStart - 1) + 1;
    const nextNewline = newContent.indexOf("\n", changedEnd);
    const lineEnd = nextNewline === -1 ? newContent.length : nextNewline;
    const windowStart = Math.max(0, Math.min(lineStart, changedStart - fenceLength));
    const windowEnd = Math.min(newContent.length, Math.max(lineEnd, changedEnd + fenceLength));
    const windowSlice = newContent.slice(windowStart, windowEnd);
    if (longestFenceRun(windowSlice, fenceChar) >= fenceLength) return null;
    return {
      from: range.sourceFrom + contentFrom + start,
      to: range.sourceFrom + contentTo - end,
      insert: newContent.slice(start, newContent.length - end),
      inheritMode: "preserve",
    };
  }

  // Info-string change only (language/meta attrs edited via a compact control).
  // This is a discrete toolbar action, not the typing hot path, so parsing the
  // pre-edit raw source to learn the old language/meta is acceptable.
  if (
    Number.isInteger(infoFrom) &&
    Number.isInteger(infoTo) &&
    infoFrom >= 0 &&
    infoTo >= infoFrom
  ) {
    const rawBefore = String(node.attrs.rawSource ?? "");
    const parsed = parseCodeFenceSource(rawBefore);
    if (parsed && parsed.content === oldContent) {
      const oldLanguage = parsed.language;
      const oldMeta = parsed.meta;
      const newLanguage = String(node.attrs.language ?? "");
      const newMeta = String(node.attrs.meta ?? "");
      if (newLanguage !== oldLanguage || newMeta !== oldMeta) {
        return {
          from: range.sourceFrom + infoFrom,
          to: range.sourceFrom + infoTo,
          insert: codeFenceInfoString(newLanguage, newMeta),
          inheritMode: "preserve",
        };
      }
    }
  }

  return null;
}
