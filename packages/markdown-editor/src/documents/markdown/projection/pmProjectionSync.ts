/**
 * Bidirectional sync helpers between a ProseMirror doc and the
 * Markdown document core.
 *
 * The sync is **call-site-driven**: the editor calls
 * {@link applyCoreCommitToPm} after every commit notification, and
 * calls {@link commitPmTransactionToCore} for transactions whose
 * `docChanged` is true.
 */

import type { Node as ProseMirrorNode, Schema } from "prosemirror-model";
import type { MarkdownDocumentCore } from "../core/MarkdownDocumentCore.js";
import type { MarkdownCommitSummary, MarkdownCommand } from "../core/MarkdownDocumentTypes.js";
import { projectMarkdownToPm } from "./MarkdownProjection.js";
import { carryBlockSources, trimmedEdit } from "./pmBlockSource.js";
import { pmDocToMarkdown } from "./pmToMarkdown.js";

/**
 * Replace a PM document's blocks with the core's current logical
 * source. Returns the new doc; the caller dispatches the
 * replacement transaction.
 */
export function applyCoreCommitToPm(core: MarkdownDocumentCore, schema: Schema): ProseMirrorNode {
  return projectMarkdownToPm(core, schema);
}

/**
 * Commit an editor change as the one source replacement it amounts to. Blocks the change did not
 * touch keep their authored text (see `pmBlockSource.ts`), so the replacement covers the edit only.
 */
export function commitPmTransactionToCore(
  core: MarkdownDocumentCore,
  before: ProseMirrorNode,
  after: ProseMirrorNode,
  meta: {
    origin: MarkdownCommand["origin"];
    label: MarkdownCommand["label"];
    coalesceKey?: string;
    timestampMs?: number;
    expectedRevision?: number;
    isolateHistory?: boolean;
    selectionBefore?: MarkdownCommand["selectionBefore"];
  },
): MarkdownCommitSummary {
  carryBlockSources(before, after);
  const edit = trimmedEdit(core.snapshot().logicalSource, pmDocToMarkdown(after));
  if (!edit) {
    return core.applyCommand({
      edits: [{ from: 0, to: 0, insert: "", inheritMode: "preserve" }],
      origin: "selection-only",
      label: "Unknown",
      expectedRevision: meta.expectedRevision,
    });
  }
  return core.applyCommand({
    edits: [{ ...edit, inheritMode: "preserve" }],
    origin: meta.origin,
    label: meta.label,
    coalesceKey: meta.coalesceKey,
    isolateHistory: meta.isolateHistory,
    timestampMs: meta.timestampMs,
    selectionBefore: meta.selectionBefore,
    expectedRevision: meta.expectedRevision,
  });
}
