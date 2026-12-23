import { useState } from "react";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { PdfPageThumb } from "./PdfPageThumb.js";
import type { PdfCommitResult } from "../pdfEditModel.js";
import { PdfCandidateVerificationError } from "../pdfSave.js";
import {
  describePageEditFailure,
  initialDraft,
  isDraftChanged,
  keptCount,
  moveEntry,
  parsePageList,
  setEntryKept,
  toWireLayout,
  turnEntry,
  validateDraft,
  type DraftLayout,
  type MergeDraft,
} from "./pageLayoutModel.js";
import { failureOf, preparePageLayout, preparePageSplit } from "./pageLayoutBridge.js";
import { verifyPreparedPageEdit } from "./pageLayoutSave.js";

export interface PdfPageOrganizerProps {
  /** Full path of the open PDF. */
  documentPath: string;
  pageCount: number;
  /** Open document, for the page pictures in each row. Rows show text only when omitted. */
  pdf?: PDFDocumentProxy;
  /** Digest of the file as the editor opened it; the native side refuses if the disk differs. */
  sourceSha256: string;
  /** Asks the host for a PDF to merge in. Resolves `null` when the person cancels. */
  pickMergeSource: () => Promise<string | null>;
  /** Asks the host for a new file to save selected pages to. Resolves `null` when cancelled. */
  pickSplitTarget: (suggestedName: string) => Promise<string | null>;
  /** Called after a same-file save so the host can reload the document from disk. */
  onSaved: (result: PdfCommitResult) => void;
}

function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

function suggestedSplitName(documentPath: string): string {
  const name = baseName(documentPath).replace(/\.pdf$/i, "");
  return `${name} selected pages.pdf`;
}

function samePath(a: string, b: string): boolean {
  return a.trim().toLowerCase() === b.trim().toLowerCase();
}

export function PdfPageOrganizer({
  documentPath,
  pageCount,
  pdf,
  sourceSha256,
  pickMergeSource,
  pickSplitTarget,
  onSaved,
}: PdfPageOrganizerProps) {
  const [draft, setDraft] = useState<DraftLayout>(() => initialDraft(pageCount));
  const [mergeOn, setMergeOn] = useState(false);
  const [mergePath, setMergePath] = useState<string | null>(null);
  const [mergeAfter, setMergeAfter] = useState(pageCount);
  const [mergePagesText, setMergePagesText] = useState("");
  const [splitText, setSplitText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);

  const kept = keptCount(draft);
  const changed = isDraftChanged(draft) || (mergeOn && mergePath !== null);

  function edit(next: DraftLayout) {
    setDraft(next);
    setError(null);
    setStatus(null);
  }

  function fail(code: string) {
    setStatus(null);
    setError(describePageEditFailure(code));
  }

  async function chooseMergeSource() {
    try {
      const picked = await pickMergeSource();
      if (picked === null) return;
      if (samePath(picked, documentPath)) {
        setError("Choose a different PDF to merge in. This document cannot be merged into itself.");
        return;
      }
      setMergePath(picked);
      setError(null);
    } catch (caught) {
      fail(failureOf(caught).code);
    }
  }

  async function saveChanges() {
    setError(null);
    setStatus(null);
    let merge: MergeDraft | null = null;
    if (mergeOn) {
      if (mergePath === null) {
        setError(describePageEditFailure("missing_merge_source"));
        return;
      }
      let pages: number[] | null = null;
      if (mergePagesText.trim() !== "") {
        const parsed = parsePageList(mergePagesText, null);
        if (!parsed.ok) {
          setError(parsed.message);
          return;
        }
        pages = parsed.pages;
      }
      merge = { afterKept: mergeAfter, pages };
    }
    const problem = validateDraft(draft, merge);
    if (problem) {
      setError(
        problem.code === "no_pages_left"
          ? describePageEditFailure("no_pages_left")
          : problem.message,
      );
      return;
    }
    if (!changed) {
      setStatus("No changes to save.");
      return;
    }
    setBusy(true);
    try {
      const prepared = await preparePageLayout({
        sourcePath: documentPath,
        expectedSourceSha256: sourceSha256,
        layout: toWireLayout(draft, merge),
        mergePath: merge ? mergePath : null,
      });
      const plan = await verifyPreparedPageEdit(prepared);
      const result = await plan.commit();
      setStatus("Saved. The document is reloading from disk.");
      // The host reloads the document and remounts or closes this panel, because the page count
      // and the draft no longer describe the file.
      onSaved(result);
    } catch (caught) {
      fail(caught instanceof PdfCandidateVerificationError ? "verification_failed" : failureOf(caught).code);
    } finally {
      setBusy(false);
    }
  }

  async function saveSelectedPages() {
    setError(null);
    setStatus(null);
    const parsed = parsePageList(splitText, pageCount);
    if (!parsed.ok) {
      setError(parsed.message);
      return;
    }
    setBusy(true);
    try {
      const target = await pickSplitTarget(suggestedSplitName(documentPath));
      if (target === null) return;
      if (samePath(target, documentPath)) {
        setError("Choose a new file name. The open PDF cannot be replaced with its own pages.");
        return;
      }
      const prepared = await preparePageSplit({
        sourcePath: documentPath,
        expectedSourceSha256: sourceSha256,
        pages: parsed.pages,
      });
      const plan = await verifyPreparedPageEdit(prepared);
      await plan.commit(target);
      setStatus(
        `Saved ${parsed.pages.length} ${parsed.pages.length === 1 ? "page" : "pages"} to ${baseName(target)}. The open document was not changed.`,
      );
    } catch (caught) {
      fail(caught instanceof PdfCandidateVerificationError ? "verification_failed" : failureOf(caught).code);
    } finally {
      setBusy(false);
    }
  }

  let position = 0;
  return (
    <section aria-label="Pages" className="flex flex-col gap-4 pt-1">
      <p className="text-muted text-sm">
        {kept} of {pageCount} {pageCount === 1 ? "page" : "pages"} kept. Changes are saved only when
        you choose Save changes.
      </p>

      <ol className="flex flex-col gap-1" aria-label="Pages in order">
        {draft.pages.map((entry, index) => {
          if (entry.kept) position += 1;
          const label = entry.kept
            ? `Page ${position}${entry.page !== position ? `, was page ${entry.page}` : ""}`
            : `Page ${entry.page}, deleted`;
          const turned = entry.degrees === 0 ? "" : `, turned ${entry.degrees} degrees`;
          return (
            <li
              key={entry.page}
              className={`flex items-center gap-3 rounded-lg p-1 text-sm ${entry.kept ? "text-paper" : "text-muted"}`}
            >
              {pdf ? (
                <span className={entry.kept ? "shrink-0" : "shrink-0 opacity-40"}>
                  <PdfPageThumb pdf={pdf} pageNumber={entry.page} turnDegrees={entry.degrees} />
                </span>
              ) : null}
              <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-3 gap-y-2">
                <span className={entry.kept ? "w-full" : "w-full line-through"}>
                  {label}
                  {turned}
                </span>
                <button
                  type="button"
                  className="vr-press vr-focus text-muted hover:text-paper disabled:opacity-50"
                  aria-label={`Move page ${entry.page} up`}
                  disabled={busy || index === 0}
                  onClick={() => edit(moveEntry(draft, index, -1))}
                >
                  Up
                </button>
                <button
                  type="button"
                  className="vr-press vr-focus text-muted hover:text-paper disabled:opacity-50"
                  aria-label={`Move page ${entry.page} down`}
                  disabled={busy || index === draft.pages.length - 1}
                  onClick={() => edit(moveEntry(draft, index, 1))}
                >
                  Down
                </button>
                <button
                  type="button"
                  className="vr-press vr-focus text-muted hover:text-paper disabled:opacity-50"
                  aria-label={`Turn page ${entry.page} clockwise`}
                  disabled={busy || !entry.kept}
                  onClick={() => edit(turnEntry(draft, index, 1))}
                >
                  Turn right
                </button>
                <button
                  type="button"
                  className="vr-press vr-focus text-muted hover:text-paper disabled:opacity-50"
                  aria-label={`Turn page ${entry.page} anticlockwise`}
                  disabled={busy || !entry.kept}
                  onClick={() => edit(turnEntry(draft, index, -1))}
                >
                  Turn left
                </button>
                <button
                  type="button"
                  className="vr-press vr-focus text-muted hover:text-paper disabled:opacity-50"
                  aria-label={entry.kept ? `Delete page ${entry.page}` : `Restore page ${entry.page}`}
                  disabled={busy || (entry.kept && kept === 1)}
                  onClick={() => edit(setEntryKept(draft, index, !entry.kept))}
                >
                  {entry.kept ? "Delete" : "Restore"}
                </button>
              </div>
            </li>
          );
        })}
      </ol>

      <fieldset className="flex flex-col gap-2 text-sm" disabled={busy}>
        <legend className="text-paper font-semibold">Merge pages from another PDF</legend>
        <label className="flex items-center gap-2 text-muted">
          <input type="checkbox" checked={mergeOn} onChange={(event) => setMergeOn(event.target.checked)} />
          Insert pages from another PDF
        </label>
        {mergeOn ? (
          <div className="flex flex-col gap-2 pl-6">
            <button type="button" className="vr-press vr-focus self-start text-muted hover:text-paper" onClick={chooseMergeSource}>
              {mergePath ? `Merging in ${baseName(mergePath)}. Choose another` : "Choose PDF to merge in"}
            </button>
            <label className="flex items-center gap-2 text-muted">
              Insert after kept page
              <input
                type="number"
                min={0}
                max={kept}
                value={mergeAfter}
                onChange={(event) => setMergeAfter(Math.min(kept, Math.max(0, Number(event.target.value) || 0)))}
                className="w-20 rounded bg-transparent px-1 text-paper"
              />
            </label>
            <label className="flex flex-col gap-1 text-muted">
              Pages to merge, such as 1-3, 5 (blank for all)
              <input
                type="text"
                value={mergePagesText}
                onChange={(event) => setMergePagesText(event.target.value)}
                className="rounded bg-transparent px-1 text-paper"
              />
            </label>
          </div>
        ) : null}
      </fieldset>

      <div className="flex flex-col gap-2 text-sm">
        <label className="flex flex-col gap-1 text-muted">
          Pages to save as a new PDF, such as 2-4 (the open document is not changed)
          <input
            type="text"
            value={splitText}
            onChange={(event) => setSplitText(event.target.value)}
            className="rounded bg-transparent px-1 text-paper"
          />
        </label>
        <button
          type="button"
          className="vr-press vr-focus self-start text-muted hover:text-paper disabled:opacity-50"
          disabled={busy}
          onClick={saveSelectedPages}
        >
          Save selected pages as a new PDF
        </button>
      </div>

      {/* Stays in view, however long the list of pages is. */}
      <div
        className="sticky -bottom-3 -mx-3 -mb-3 flex items-center justify-between gap-3 border-t px-3 py-3"
        style={{ background: "var(--surface)", borderColor: "var(--line)" }}
      >
        <button
          type="button"
          className="vr-press vr-focus rounded-md px-3.5 py-1.5 text-sm font-semibold disabled:opacity-40"
          style={{ background: "var(--paper)", color: "var(--ink)" }}
          disabled={busy || !changed}
          onClick={saveChanges}
        >
          Save changes
        </button>
        {busy ? (
          <span role="status" className="text-muted text-sm">
            Saving
          </span>
        ) : null}
      </div>

      {error ? (
        <p role="alert" className="text-sm text-paper">
          {error}
        </p>
      ) : null}
      {status ? (
        <p role="status" className="text-sm text-muted">
          {status}
        </p>
      ) : null}
    </section>
  );
}
