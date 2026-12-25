import {
  useCallback,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from "react";
import {
  baseName,
  formatFromPath,
  isUntitled,
  safeFileStem,
  untitledTitle,
  type LoadedDocument,
  type ViewMode,
  type FileFingerprint,
} from "@rightkit/document-core/documents/types";
import { isWebDocument } from "@rightkit/document-core/documents/web/webUrl";
import {
  readDocument,
  writeDocument,
  writeDocumentBytes,
  copyDocument,
  saveFileDialog,
  regrantSavedTarget,
  fileFingerprint,
  parseHostError,
  type WriteDocumentResult,
} from "@rightkit/document-core/state/tauriBridge";
import { recordRecent } from "../state/library.js";
import type { DocumentTabs } from "./useDocumentTabs.js";
import { discardDocxExports, isLatestDocxExport } from "@rightkit/docx-editor/documents/docx/docxExports";
import {
  clearImageEditSnapshot,
  defaultImageSaveName,
  editableImageOutputForPath,
  getImageEditSnapshot,
} from "@rightkit/media-ui";
import { clearDraft, clearFileDraft, noteReload, reloadCount, writeFileDraft } from "./documentDrafts.js";
import { logEvent, logPerf, type DiagnosticEvent } from "@rightkit/document-core/state/diagnostics";
import { pdfEditRefusal } from "../documents/pdf/pdfEditRefusal.js";
import { toast } from "@rightkit/platform-ui/headless";
import { incDiskWrites } from "@rightkit/document-core/documents/perfEventCounters";
import type { ImageSaveFunction, ImageSavePayload } from "@rightkit/media-ui";
import { resolveDocumentDrafts } from "./draftResolution.js";
import type { BlockDraftRegistry } from "@rightkit/document-core/app/blockDrafts";
import type { PdfSaveFunction } from "../documents/pdf/pdfEditor.js";
import type { PdfCommitResult, PdfSavePlan } from "../documents/pdf/pdfEditModel.js";
import { notices } from "../notices.js";

// Save-As default name for an untitled buffer: seed the dialog with the same first-line title shown in
// the tab/titlebar (filesystem-sanitized), or "untitled.<ext>" when the buffer is empty/unusable.
function untitledSaveName(text: string, ext: string): string {
  const stem = safeFileStem(untitledTitle(text));
  return stem && stem !== "Untitled" ? `${stem}.${ext}` : notices().untitledFileName(ext);
}

/** Drop `path` from a dirty-flag set only when present (identity-preserving for React). */
function dropPathFromSet(setter: Dispatch<SetStateAction<Set<string>>>, path: string): void {
  setter((current) => {
    if (!current.has(path)) return current;
    const next = new Set(current);
    next.delete(path);
    return next;
  });
}

/** Re-add `path` to a dirty-flag set after a failed save — but only when it was already dirty
 *  before the attempt, so a failed save on a clean document doesn't fabricate dirty state. */
function restorePathToSet(
  setter: Dispatch<SetStateAction<Set<string>>>,
  path: string,
  wasDirty: boolean,
): void {
  if (!wasDirty) return;
  setter((current) => (current.has(path) ? current : new Set(current).add(path)));
}

/** Keep a PDF dirty when disk commit succeeded but active memory still has newer edits. */
function retainPathAsDirty(setter: Dispatch<SetStateAction<Set<string>>>, path: string): void {
  setter((current) => (current.has(path) ? current : new Set(current).add(path)));
}

/** Shared performSave success tail: perf log + success toast (unless silent), returning the
 *  saved path. */
function saveSucceeded(
  perfLabel: DiagnosticEvent,
  startedAt: number,
  savedPath: string,
  silent: boolean | undefined,
): string {
  logPerf(perfLabel, startedAt);
  if (!silent) toast(notices().saved(baseName(savedPath)), "success");
  return savedPath;
}

function saveErrorMessage(error: unknown): string {
  return notices().saveFailed(pdfEditRefusal(error));
}

function isWriteConflict(error: unknown): boolean {
  return parseHostError(error).code === "write_conflict";
}

/** Shared performSave failure tail: surface the error and log it, returning null. */
function saveFailed(
  setError: Dispatch<SetStateAction<string | null>>,
  startedAt: number,
  error: unknown,
): null {
  setError(saveErrorMessage(error));
  logPerf("save:error", startedAt);
  return null;
}

function writeResult(result: WriteDocumentResult | string): {
  encoding: string;
  sourceSha256?: string;
} {
  if (typeof result === "string") return { encoding: result };
  return result;
}

/** Shared "build → commit → didCommit" sequence for the PDF save-plan path (Save and Save As). */
async function runPdfSavePlan(
  buildPlan: () => Promise<PdfSavePlan>,
  target?: string,
): Promise<PdfCommitResult> {
  const plan = await buildPlan();
  // Preserve the exact call shape: Save commits with no argument, Save As with a target.
  const result = target === undefined ? await plan.commit() : await plan.commit(target);
  await plan.didCommit(result);
  incDiskWrites(1);
  return result;
}

interface DocumentSaverDeps {
  editsRef: DocumentTabs["editsRef"];
  writeEdits: DocumentTabs["writeEdits"];
  setDocxDirty: DocumentTabs["setDocxDirty"];
  setPdfDirty: DocumentTabs["setPdfDirty"];
  pdfDirtyRef: DocumentTabs["pdfDirtyRef"];
  setOpenDocs: DocumentTabs["setOpenDocs"];
  setActivePath: DocumentTabs["setActivePath"];
  setViews: Dispatch<SetStateAction<Record<string, ViewMode>>>;
  setError: Dispatch<SetStateAction<string | null>>;
  setConflict?: (path: string | null) => void;
  fingerprints: MutableRefObject<Map<string, FileFingerprint>>;
  refreshLibrary: () => Promise<void>;
  imageSaver: MutableRefObject<ImageSaveFunction | null>;
  imageSaversRef: MutableRefObject<Map<string, ImageSaveFunction>>;
  docxSaver: MutableRefObject<(() => Promise<ArrayBuffer | null>) | null>;
  docxSaversRef: MutableRefObject<Map<string, () => Promise<ArrayBuffer | null>>>;
  pdfSaversRef: MutableRefObject<Map<string, PdfSaveFunction>>;
  pdfSavePlansRef: MutableRefObject<Map<string, () => Promise<PdfSavePlan>>>;
  clearImageDirty: (path: string) => void;
  writeImagePayload: (
    path: string,
    payload: ImageSavePayload,
    isLatest: (() => boolean) | undefined,
    expectedSourceSha256: string | undefined,
  ) => Promise<boolean>;
  releaseReplacedBackingPath: (oldPath: string, newPath: string) => void;
  /** Whether a tab shows `path` and holds unsaved edits. */
  hasOpenEdits: (path: string) => boolean;
  withTabKey: <T extends LoadedDocument>(doc: T, existingKey?: string) => T;
  blockDrafts?: BlockDraftRegistry;
}

/**
 * Save / Save-As across every document format: text/markdown/mdx (writeDocument), DOCX (bytes +
 * Save-As tab replacement), and images (payload write + Save-As tab replacement). Extracted verbatim
 * from useDocuments — bodies, error handling, toasts, and fingerprint/dirty bookkeeping are unchanged.
 * `markSelfSaved` + `refreshFingerprint` are owned here (this hook is the only writer of self-saved
 * echo suppression and post-write fingerprints for save operations); `refreshFingerprint` is also
 * exposed so the orchestrator's reload/reload-adjacent code can reuse the exact same fingerprint map.
 */
export function useDocumentSaver({
  editsRef,
  writeEdits,
  setDocxDirty,
  setPdfDirty,
  pdfDirtyRef,
  setOpenDocs,
  setActivePath,
  setViews,
  setError,
  setConflict,
  fingerprints,
  refreshLibrary,
  imageSaver,
  imageSaversRef,
  docxSaver,
  docxSaversRef,
  pdfSaversRef,
  pdfSavePlansRef,
  clearImageDirty,
  writeImagePayload,
  releaseReplacedBackingPath,
  hasOpenEdits,
  withTabKey,
  blockDrafts,
}: DocumentSaverDeps) {
  const selfSaved = useRef<Set<string>>(new Set());
  const inFlightSaves = useRef<Map<string, Promise<string | null>>>(new Map());
  const pendingSaveCounts = useRef<Map<string, number>>(new Map());
  // Synchronous mirror used by the file watcher before React can render the pending-path state.
  // Update this before invoking any awaited writer, then clear it only after the operation settles.
  const pendingSavePathsRef = useRef<ReadonlySet<string>>(new Set());
  const pendingFingerprintRefreshes = useRef<Map<string, Promise<void>>>(new Map());
  const [pendingSavePaths, setPendingSavePaths] = useState<Set<string>>(() => new Set());

  const waitForFingerprint = useCallback(async (path: string) => {
    await pendingFingerprintRefreshes.current.get(path);
  }, []);

  const runSaveOnce = useCallback(
    (path: string, key: string, operation: () => Promise<string | null>) => {
      const existing = inFlightSaves.current.get(key);
      if (existing) return existing;
      pendingSaveCounts.current.set(path, (pendingSaveCounts.current.get(path) ?? 0) + 1);
      const pendingNow = new Set(pendingSavePathsRef.current);
      pendingNow.add(path);
      pendingSavePathsRef.current = pendingNow;
      setPendingSavePaths((prev) => (prev.has(path) ? prev : new Set(prev).add(path)));
      const pending = operation()
        .then(
          async (value) => {
            await waitForFingerprint(path);
            return value;
          },
          async (error) => {
            await waitForFingerprint(path);
            throw error;
          },
        )
        .finally(() => {
          if (inFlightSaves.current.get(key) === pending) inFlightSaves.current.delete(key);
          const remaining = (pendingSaveCounts.current.get(path) ?? 1) - 1;
          if (remaining > 0) return pendingSaveCounts.current.set(path, remaining);
          pendingSaveCounts.current.delete(path);
          const pendingNow = new Set(pendingSavePathsRef.current);
          pendingNow.delete(path);
          pendingSavePathsRef.current = pendingNow;
          setPendingSavePaths((prev) => {
            if (!prev.has(path)) return prev;
            const next = new Set(prev);
            next.delete(path);
            return next;
          });
        });
      inFlightSaves.current.set(key, pending);
      return pending;
    },
    [waitForFingerprint],
  );

  const markSelfSaved = useCallback((path: string) => {
    selfSaved.current.add(path);
    setTimeout(() => selfSaved.current.delete(path), 500);
  }, []);

  // Capture a file's current fingerprint after our own write so a later activation doesn't mistake
  // our save for an external change. A miss just means the next activation reloads.
  // `sourceSha256` is the digest of the bytes just written. It comes from the write and not from the
  // disk, so a program that writes right after us is still found by the next save.
  const refreshFingerprint = useCallback(
    (path: string, sourceSha256?: string): Promise<void> => {
      // Time and size 0 mean "can't tell". The digest of our own write stays, so the next save is
      // still checked.
      const forgetStat = () => {
        if (sourceSha256) fingerprints.current.set(path, { mtimeMs: 0, size: 0, sourceSha256 });
        else fingerprints.current.delete(path);
      };
      const refresh = fileFingerprint(path)
        .then((fp) => {
          // A miss must not leave the pre-write fingerprint behind: the watcher would read it as
          // "differs from ours" and treat our own echo as external (or, worse, trust a stale base).
          if (fp) fingerprints.current.set(path, { ...fp, sourceSha256 });
          else forgetStat();
        })
        .catch(() => {
          forgetStat();
          logEvent("fingerprint:error");
        });
      pendingFingerprintRefreshes.current.set(path, refresh);
      void refresh.finally(() => {
        if (pendingFingerprintRefreshes.current.get(path) === refresh)
          pendingFingerprintRefreshes.current.delete(path);
      });
      return refresh;
    },
    [fingerprints],
  );

  // A quick look before a Word, image or PDF save: the file's fingerprint against the one stored at
  // read or last save. The write itself compares the digest. Waits for a refresh still running from the
  // previous save, which would otherwise make our own write look external.
  const changedOnDisk = useCallback(
    async (path: string): Promise<boolean> => {
      await waitForFingerprint(path);
      const known = fingerprints.current.get(path);
      if (!known?.mtimeMs) return false;
      const current = await fileFingerprint(path);
      return !!current && (current.mtimeMs !== known.mtimeMs || current.size !== known.size);
    },
    [fingerprints, waitForFingerprint],
  );

  // The digest a Save As sends. Over an open file that is gone from disk it sends none: there is no
  // version to protect, and the old digest would refuse the save for good. The stored one stays, for
  // a drive that was only out of reach.
  const saveAsDigest = useCallback(
    async (target: string): Promise<string | undefined> => {
      const digest = fingerprints.current.get(target)?.sourceSha256;
      return digest && (await fileFingerprint(target)) ? digest : undefined;
    },
    [fingerprints],
  );

  // Save As takes over the tab of a file that is open elsewhere. Not while that tab holds edits: they
  // would be lost.
  const targetHasOtherEdits = useCallback(
    (doc: LoadedDocument, target: string): boolean => {
      if (target === doc.path || !hasOpenEdits(target)) return false;
      setError(notices().saveTargetHasEdits(baseName(target)));
      return true;
    },
    [hasOpenEdits, setError],
  );

  // Put the saved copy in the tab of `doc`. A second tab of the same file goes, with what it kept.
  const replaceTab = useCallback(
    (doc: LoadedDocument, target: string, saved: LoadedDocument) => {
      noteReload(target);
      discardDocxExports(target);
      clearImageEditSnapshot(target);
      setOpenDocs((prev) =>
        prev
          .filter((d) => d.path === doc.path || d.path !== target)
          .map((d) =>
            d.path === doc.path
              ? {
                  ...withTabKey(saved, d.tabKey),
                  // Saved image edits are in the file now, so the viewer starts anew on it.
                  reloadSeq: (d.reloadSeq ?? 0) + (saved.format === "image" ? 1 : 0),
                }
              : d,
          ),
      );
    },
    [setOpenDocs, withTabKey],
  );

  // Post-write bookkeeping for an in-place save: suppress the watcher echo and refresh the stored
  // fingerprint so a later activation doesn't mistake our write for an external change.
  const markSavedInPlace = useCallback(
    (path: string, sourceSha256?: string) => {
      markSelfSaved(path);
      void refreshFingerprint(path, sourceSha256);
    },
    [markSelfSaved, refreshFingerprint],
  );

  // Shared Save-As epilogue for the byte/payload writes (image, docx, pdf): re-grant the target so
  // its stream stays readable, re-read it (fresh revocable token + fingerprint), swap the tab to
  // the saved copy, clear the format's dirty flag, activate it, then update recents + library.
  // Per-format differences come in through `opts`: whether the echo suppression marks the target,
  // which dirty flag to clear, and whether to toast. `regrantPath` overrides the path re-granted
  // when the writer reports a committed path that differs from `target` (PDF save plans).
  const finishSaveAsSwap = useCallback(
    async (
      doc: LoadedDocument,
      target: string,
      opts: {
        regrantPath?: string;
        markSaved?: boolean;
        clearDirty?: () => void;
        toastSaved?: boolean;
        /** Whether the copy still holds every edit; asked right before the tab is replaced. */
        isLatest?: () => boolean;
        sourceSha256?: string;
      } = {},
    ): Promise<string | null> => {
      const readableTarget = (await regrantSavedTarget(opts.regrantPath ?? target)) ?? target;
      if (opts.markSaved) markSelfSaved(readableTarget);
      const loaded = await readDocument(readableTarget);
      if (opts.isLatest && !opts.isLatest()) {
        // Edited since the copy was made: the tab stays as it is, with its unsaved mark.
        if (target === doc.path) await refreshFingerprint(target, opts.sourceSha256);
        toast(notices().savedNewerEditsRemain(baseName(target)), "success");
        return null;
      }
      // Edited in its own tab since the check before the write: that tab stays too.
      if (targetHasOtherEdits(doc, target)) return null;
      if (loaded.fingerprint) fingerprints.current.set(target, loaded.fingerprint);
      releaseReplacedBackingPath(doc.path, target);
      replaceTab(doc, target, loaded);
      setViews((v) => ({ ...v, [target]: v[doc.path] ?? "preview" }));
      opts.clearDirty?.();
      setActivePath(target);
      await recordRecent(loaded);
      await refreshLibrary();
      if (opts.toastSaved) toast(notices().saved(baseName(target)), "success");
      return target;
    },
    [
      fingerprints,
      markSelfSaved,
      refreshFingerprint,
      refreshLibrary,
      releaseReplacedBackingPath,
      replaceTab,
      setActivePath,
      setViews,
      targetHasOtherEdits,
    ],
  );

  const onImageSaveAs = useCallback(
    async (doc: LoadedDocument): Promise<string | null> => {
      const requested = await saveFileDialog(defaultImageSaveName(doc.path), "image");
      if (!requested) return null;
      const output = editableImageOutputForPath(requested);
      if (!output) {
        setError(notices().imageCopyExtensions);
        return null;
      }
      const target = requested;
      if (targetHasOtherEdits(doc, target)) return null;
      const exportedEdit = getImageEditSnapshot(doc.path)?.edit;
      const wasDirty = hasOpenEdits(doc.path);
      // An unedited picture gets its first, empty edit when the full-size one loads for the export.
      const isLatest = () =>
        wasDirty
          ? getImageEditSnapshot(doc.path)?.edit === exportedEdit
          : !hasOpenEdits(doc.path);
      let keepShownVersion = () => {};
      try {
        const payload = await imageSaver.current?.(output);
        if (!payload) return null;
        const digest = await saveAsDigest(target);
        if (targetHasOtherEdits(doc, target)) return null;
        const shown = fingerprints.current.get(target);
        // A second tab of the target that stays still shows the version from before the write.
        if (target !== doc.path)
          keepShownVersion = () => {
            if (shown) fingerprints.current.set(target, shown);
            else fingerprints.current.delete(target);
          };
        await writeImagePayload(target, payload, isLatest, digest);
        incDiskWrites(1);
        return await finishSaveAsSwap(doc, target, {
          isLatest,
          // Stored by writeImagePayload.
          sourceSha256: fingerprints.current.get(target)?.sourceSha256,
          clearDirty: () => {
            keepShownVersion = () => {}; // The tab shows the new version now.
            clearImageDirty(doc.path);
          },
        });
      } catch (e) {
        if (isWriteConflict(e)) setConflict?.(target);
        else setError(saveErrorMessage(e));
        return null;
      } finally {
        keepShownVersion();
      }
    },
    [
      clearImageDirty,
      fingerprints,
      finishSaveAsSwap,
      saveAsDigest,
      targetHasOtherEdits,
      hasOpenEdits,
      imageSaver,
      setConflict,
      setError,
      writeImagePayload,
    ],
  );

  const onSaveAsRef = useRef<((doc: LoadedDocument) => Promise<string | null>) | null>(null);

  // Shared PDF save skeleton for Save (in-place) and Save As (target): resolve the save plan or
  // the live bytes, write them, then run the matching epilogue. `options.target` selects it —
  // undefined = in-place (markSavedInPlace + saveSucceeded), defined = tab swap (finishSaveAsSwap).
  // Any failure restores the pre-attempt dirty flag and logs the perf-tagged error.
  const performPdfSave = useCallback(
    async (
      doc: LoadedDocument,
      startedAt: number,
      options: { target?: string; silent?: boolean } = {},
    ): Promise<string | null> => {
      const { target, silent } = options;
      // A failed save must not fabricate a dirty state: only re-add `doc.path` to `pdfDirty` on
      // failure if it was ALREADY dirty before this attempt started (there are real unsaved
      // edits to preserve). Pressing Save on an already-clean PDF that fails for unrelated
      // reasons (e.g. a disk/permission error) must not flip its tab to "unsaved".
      const wasDirty = pdfDirtyRef.current.has(doc.path);
      const succeed = async (
        savedPath: string,
        regrantPath?: string,
        sourceSha256?: string,
      ): Promise<string | null> => {
        if (target === undefined) {
          markSavedInPlace(savedPath, sourceSha256);
          dropPathFromSet(setPdfDirty, doc.path);
          return saveSucceeded("save:pdf", startedAt, savedPath, silent);
        }
        const saved = await finishSaveAsSwap(doc, target, {
          regrantPath,
          markSaved: true,
          clearDirty: () => dropPathFromSet(setPdfDirty, doc.path),
          toastSaved: true,
        });
        if (!saved) restorePathToSet(setPdfDirty, doc.path, wasDirty);
        return saved;
      };
      const buildPlan = pdfSavePlansRef.current.get(doc.path);
      if (buildPlan) {
        try {
          if (target === undefined && (await changedOnDisk(doc.path))) {
            setConflict?.(doc.path);
            logPerf("save:conflict", startedAt);
            return null;
          }
          const result = await runPdfSavePlan(buildPlan, target);
          if (result.preservedUnsavedEdits) {
            if (target === undefined || result.committedPath === doc.path)
              markSavedInPlace(result.committedPath);
            retainPathAsDirty(setPdfDirty, doc.path);
            logPerf("save:pdf", startedAt);
            if (!silent)
              toast(notices().savedNewerEditsRemain(baseName(result.committedPath)), "success");
            return null;
          }
          return await succeed(result.committedPath, result.committedPath);
        } catch (e) {
          restorePathToSet(setPdfDirty, doc.path, wasDirty);
          // The edits belong to the bytes that were opened, and the file now holds others.
          if (["stale_source", "write_conflict"].includes(parseHostError(e).code)) {
            setConflict?.(doc.path);
            logPerf("save:conflict", startedAt);
            return null;
          }
          return saveFailed(setError, startedAt, e);
        }
      }
      const pdfSaver = pdfSaversRef.current.get(doc.path);
      // Native PDFKit reading deliberately does not mount pdf.js, so a clean native PDF has no
      // save plan or byte serializer. Save is still a successful no-op; only a dirty document needs
      // a serializer. Save As uses the brokered byte-for-byte copy command so signatures,
      // encryption, widgets, and other PDF features survive untouched.
      if (!pdfSaver && !wasDirty) {
        if (target === undefined) {
          return saveSucceeded("save:pdf", startedAt, doc.path, silent);
        }
        try {
          if (target === doc.path) {
            return saveSucceeded("save:pdf", startedAt, target, undefined);
          }
          await copyDocument(doc.path, target);
          incDiskWrites(1);
          return await succeed(target);
        } catch (e) {
          return saveFailed(setError, startedAt, e);
        }
      }
      let bytes: Uint8Array | null | undefined;
      try {
        bytes = await pdfSaver?.();
      } catch (e) {
        restorePathToSet(setPdfDirty, doc.path, wasDirty);
        return saveFailed(setError, startedAt, e);
      }
      if (!bytes) {
        restorePathToSet(setPdfDirty, doc.path, wasDirty);
        setError(notices().pdfSerializeFailed);
        return null;
      }
      const savedPath = target ?? doc.path;
      try {
        if (target === undefined && (await changedOnDisk(savedPath))) {
          restorePathToSet(setPdfDirty, doc.path, wasDirty);
          setConflict?.(doc.path);
          logPerf("save:conflict", startedAt);
          return null;
        }
        const digest =
          target === undefined
            ? fingerprints.current.get(savedPath)?.sourceSha256
            : await saveAsDigest(target);
        if (targetHasOtherEdits(doc, savedPath)) {
          restorePathToSet(setPdfDirty, doc.path, wasDirty);
          return null;
        }
        const written = await writeDocumentBytes(savedPath, bytes.slice().buffer, digest);
        incDiskWrites(1);
        return await succeed(savedPath, undefined, written.sourceSha256);
      } catch (e) {
        restorePathToSet(setPdfDirty, doc.path, wasDirty);
        if (isWriteConflict(e)) {
          setConflict?.(savedPath);
          logPerf("save:conflict", startedAt);
          return null;
        }
        return saveFailed(setError, startedAt, e);
      }
    },
    [
      changedOnDisk,
      fingerprints,
      finishSaveAsSwap,
      saveAsDigest,
      markSavedInPlace,
      targetHasOtherEdits,
      pdfDirtyRef,
      pdfSaversRef,
      pdfSavePlansRef,
      setConflict,
      setError,
      setPdfDirty,
    ],
  );

  const performSave = useCallback(
    async (
      doc: LoadedDocument,
      options: { silent?: boolean; resolveDrafts?: boolean } = {},
    ): Promise<string | null> => {
      const startedAt = performance.now();
      logEvent("save:start");
      if (isWebDocument(doc)) return null;
      // A manual save resolves the target document's block drafts first (Done → commit → then the
      // save writes the committed source). Autosave passes resolveDrafts:false — it must never
      // commit a draft. Failed/cancelled resolution stops the write entirely.
      if (options.resolveDrafts !== false && blockDrafts) {
        const outcome = await resolveDocumentDrafts(blockDrafts, doc.path, "manual-save", "done");
        if (outcome !== "resolved") return null;
      }
      if (doc.format === "image") {
        const output = editableImageOutputForPath(doc.path);
        if (!output) return onImageSaveAs(doc);
        // Lifecycle routes can save a background tab. Its mounted saver remains registered by path,
        // while imageSaver only mirrors the active tab.
        const exportedEdit = getImageEditSnapshot(doc.path)?.edit;
        const reloadsBefore = reloadCount(doc.path);
        try {
          const payload = await (imageSaversRef.current.get(doc.path) ?? imageSaver.current)?.(
            output,
          );
          if (!payload) return null;
          if (await changedOnDisk(doc.path)) {
            setConflict?.(doc.path);
            logPerf("save:conflict", startedAt);
            return null;
          }
          if (reloadCount(doc.path) !== reloadsBefore) return null;
          const complete = await writeImagePayload(
            doc.path,
            payload,
            () => getImageEditSnapshot(doc.path)?.edit === exportedEdit,
            fingerprints.current.get(doc.path)?.sourceSha256,
          );
          incDiskWrites(1);
          if (!complete) {
            logPerf("save:image", startedAt);
            if (!options.silent)
              toast(notices().savedNewerEditsRemain(baseName(doc.path)), "success");
            return null;
          }
          return saveSucceeded("save:image", startedAt, doc.path, options.silent);
        } catch (e) {
          if (isWriteConflict(e)) {
            setConflict?.(doc.path);
            logPerf("save:conflict", startedAt);
            return null;
          }
          return saveFailed(setError, startedAt, e);
        }
      }
      if (doc.format === "pdf") {
        return performPdfSave(doc, startedAt, { silent: options.silent });
      }
      const text = editsRef.current[doc.path] ?? doc.content;
      if (isUntitled(doc.path)) return onSaveAsRef.current?.(doc) ?? null;
      // A lossy decode already holds U+FFFD where the original bytes were undecodable, so writing it
      // back in place would destroy those bytes. Refuse (autosave included) and leave Save As as the path.
      if (doc.lossy) {
        if (!options.silent)
          setError(
            notices().undecodableSaveRefused,
          );
        return null;
      }
      try {
        const result = writeResult(
          await writeDocument(doc.path, text, doc.encoding, doc.sourceSha256),
        );
        const written = result.encoding;
        incDiskWrites(1);
        // The write is awaited, and the user can keep typing while it runs (a slow or network
        // disk). Text typed in that window is newer than what was written: it must stay in the
        // edit buffer and keep its recovery draft, never be replaced by the saved text.
        const typedDuringSave = (editsRef.current[doc.path] ?? text) !== text;
        markSavedInPlace(doc.path);
        if (!typedDuringSave) {
          clearDraft(doc.path);
          clearFileDraft(doc.path);
        }
        setOpenDocs((prev) =>
          prev.map((d) =>
            d.path === doc.path
              ? {
                  ...d,
                  content: text,
                  encoding: written,
                  sourceSha256: result.sourceSha256 ?? d.sourceSha256,
                }
              : d,
          ),
        );
        if (!typedDuringSave) writeEdits((e) => ({ ...e, [doc.path]: text }));
        // Newer text is still unsaved, so this is not a complete save: report null so callers
        // (close, quit, Close All) keep the tab open instead of tearing down the newer keystrokes.
        if (typedDuringSave) {
          logPerf("save:text", startedAt);
          if (!options.silent)
            toast(notices().savedNewerEditsRemain(baseName(doc.path)), "success");
          return null;
        }
        return saveSucceeded("save:text", startedAt, doc.path, options.silent);
      } catch (e) {
        if (isWriteConflict(e)) {
          setConflict?.(doc.path);
          logPerf("save:conflict", startedAt);
          return null;
        }
        return saveFailed(setError, startedAt, e);
      }
    },
    [
      fingerprints,
      writeEdits,
      editsRef,
      setOpenDocs,
      writeImagePayload,
      onImageSaveAs,
      imageSaver,
      imageSaversRef,
      markSavedInPlace,
      setError,
      setConflict,
      blockDrafts,
      performPdfSave,
    ],
  );

  const onSave = useCallback(
    (doc: LoadedDocument, options: { silent?: boolean; resolveDrafts?: boolean } = {}) =>
      runSaveOnce(doc.path, `save:${doc.path}`, () => performSave(doc, options)),
    [performSave, runSaveOnce],
  );

  // DOCX Save As: grab the live bytes from the editor, write them to a chosen path, then REPLACE the
  // active tab with the saved copy (mirrors text Save As — Word-style "you're now editing the new
  // file", not two tabs). Re-reading the saved file mints a fresh revocable stream token.
  const performDocxSaveAs = useCallback(
    async (doc: LoadedDocument, buffer?: ArrayBuffer): Promise<string | null> => {
      // Save As may be reached from Close All/quit for a background DOCX tab. Read its path-owned
      // saver instead of whichever tab is active.
      const ab = buffer ?? (await (docxSaversRef.current.get(doc.path) ?? docxSaver.current)?.());
      if (!ab) return null;
      const target = await saveFileDialog(
        isUntitled(doc.path)
          ? untitledSaveName(editsRef.current[doc.path] ?? "", "docx")
          : baseName(doc.path),
        "docx",
      );
      if (!target || targetHasOtherEdits(doc, target)) return null;
      try {
        const digest = await saveAsDigest(target);
        if (targetHasOtherEdits(doc, target)) return null;
        const written = await writeDocumentBytes(target, ab, digest);
        incDiskWrites(1);
        return await finishSaveAsSwap(doc, target, {
          markSaved: true,
          isLatest: () => isLatestDocxExport(doc.path, ab),
          sourceSha256: written.sourceSha256,
          clearDirty: () => dropPathFromSet(setDocxDirty, doc.path),
        });
      } catch (e) {
        if (isWriteConflict(e)) setConflict?.(target);
        else setError(saveErrorMessage(e));
        return null;
      }
    },
    [
      finishSaveAsSwap,
      saveAsDigest,
      targetHasOtherEdits,
      setDocxDirty,
      docxSaver,
      docxSaversRef,
      editsRef,
      setConflict,
      setError,
    ],
  );

  const onDocxSaveAs = useCallback(
    (doc: LoadedDocument, buffer?: ArrayBuffer) =>
      runSaveOnce(doc.path, `docx-save-as:${doc.path}`, () => performDocxSaveAs(doc, buffer)),
    [performDocxSaveAs, runSaveOnce],
  );

  const performSaveAs = useCallback(
    async (doc: LoadedDocument): Promise<string | null> => {
      if (isWebDocument(doc)) return null;
      if (doc.format === "docx") return onDocxSaveAs(doc);
      if (doc.format === "image") return onImageSaveAs(doc);
      if (doc.format === "pdf") {
        const target = await saveFileDialog(baseName(doc.path), "pdf");
        if (!target || targetHasOtherEdits(doc, target)) return null;
        return performPdfSave(doc, performance.now(), { target });
      }
      const text = editsRef.current[doc.path] ?? doc.content;
      const target = await saveFileDialog(
        isUntitled(doc.path)
          ? untitledSaveName(
              editsRef.current[doc.path] ?? "",
              doc.format === "mdx" ? "mdx" : doc.format,
            )
          : baseName(doc.path),
        doc.format,
      );
      if (!target || targetHasOtherEdits(doc, target)) return null;
      try {
        const result = writeResult(await writeDocument(target, text, doc.encoding));
        const written = result.encoding;
        incDiskWrites(1);
        if (targetHasOtherEdits(doc, target)) return null;
        markSelfSaved(target); // suppress the watcher echo from our own write on the newly-watched target
        void refreshFingerprint(target);
        releaseReplacedBackingPath(doc.path, target);
        const newDoc: LoadedDocument = {
          path: target,
          displayName: baseName(target),
          format: formatFromPath(target),
          content: text,
          encoding: written,
          sourceSha256: result.sourceSha256,
        };
        const newer = editsRef.current[doc.path] ?? text;
        const typedSince = newer !== text;
        replaceTab(doc, target, newDoc);
        setViews((v) => ({ ...v, [target]: v[doc.path] ?? "preview" }));
        writeEdits((e) => {
          const n = { ...e };
          delete n[doc.path];
          // With what was typed during the write.
          n[target] = e[doc.path] ?? text;
          return n;
        });
        clearDraft(doc.path);
        clearFileDraft(doc.path);
        // Drafts are written on a keystroke: what was typed during the write needs one now.
        if (typedSince) writeFileDraft(target, { base: text, text: newer });
        setActivePath(target);
        await recordRecent(newDoc);
        await refreshLibrary();
        toast(
          typedSince
            ? notices().savedNewerEditsRemain(baseName(target))
            : notices().saved(baseName(target)),
          "success",
        );
        // Null keeps Close All from closing a tab that holds newer text.
        return typedSince ? null : target;
      } catch (e) {
        setError(saveErrorMessage(e));
        return null;
      }
    },
    [
      refreshLibrary,
      markSelfSaved,
      releaseReplacedBackingPath,
      writeEdits,
      onDocxSaveAs,
      onImageSaveAs,
      editsRef,
      replaceTab,
      targetHasOtherEdits,
      setViews,
      setActivePath,
      refreshFingerprint,
      setError,
      performPdfSave,
    ],
  );
  const onSaveAs = useCallback(
    (doc: LoadedDocument) => runSaveOnce(doc.path, `save-as:${doc.path}`, () => performSaveAs(doc)),
    [performSaveAs, runSaveOnce],
  );
  onSaveAsRef.current = onSaveAs;

  return {
    onSave,
    onSaveAs,
    onDocxSaveAs,
    onImageSaveAs,
    markSelfSaved,
    refreshFingerprint,
    changedOnDisk,
    selfSaved,
    pendingSavePaths,
    pendingSavePathsRef,
  };
}
