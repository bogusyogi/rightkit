import { useCallback, useRef, type Dispatch, type SetStateAction } from "react";
import { writeDocumentBytes } from "@rightkit/document-core/state/tauriBridge";
import { errorMessage } from "@rightkit/document-core/state/errors";
import { isDiscardedDocxExport, isLatestDocxExport } from "@rightkit/docx-editor/documents/docx/docxExports";
import type { ImageSaveFunction, ImageSavePayload } from "@rightkit/media-ui";
import type { PdfSaveFunction } from "../documents/pdf/pdfEditor.js";
import type { PdfSavePlan } from "../documents/pdf/pdfEditModel.js";

interface FormatDirtyStateDeps {
  setError: Dispatch<SetStateAction<string | null>>;
  setDocxDirty: Dispatch<SetStateAction<Set<string>>>;
  setPdfDirty: Dispatch<SetStateAction<Set<string>>>;
  setImageDirty: Dispatch<SetStateAction<Set<string>>>;
  markSelfSaved: (path: string) => void;
  refreshFingerprint: (path: string) => Promise<void>;
  changedOnDisk: (path: string) => Promise<boolean>;
  setConflict: (path: string | null) => void;
  onDirty?: (path: string) => void;
}

export function useFormatDirtyState({
  setError,
  setDocxDirty,
  setPdfDirty,
  setImageDirty,
  markSelfSaved,
  refreshFingerprint,
  changedOnDisk,
  setConflict,
  onDirty,
}: FormatDirtyStateDeps) {
  const docxSaver = useRef<(() => Promise<ArrayBuffer | null>) | null>(null);
  const pdfSaversRef = useRef<Map<string, PdfSaveFunction>>(new Map());
  const pdfSavePlansRef = useRef<Map<string, () => Promise<PdfSavePlan>>>(new Map());
  const imageSaver = useRef<ImageSaveFunction | null>(null);
  const docxSaversRef = useRef<Map<string, () => Promise<ArrayBuffer | null>>>(new Map());
  const imageSaversRef = useRef<Map<string, ImageSaveFunction>>(new Map());
  // One dirty-set pattern for DOCX and image: a path is added or removed through these helpers,
  // each a no-op when the set already matches (so repeated edits never churn state).
  const addDirtyPath = useCallback(
    (setter: Dispatch<SetStateAction<Set<string>>>, path: string) => {
      setter((s) => (s.has(path) ? s : new Set(s).add(path)));
    },
    [],
  );
  const removeDirtyPath = useCallback(
    (setter: Dispatch<SetStateAction<Set<string>>>, path: string) => {
      setter((s) => {
        if (!s.has(path)) return s;
        const n = new Set(s);
        n.delete(path);
        return n;
      });
    },
    [],
  );

  // Writes to one file run in turn, each after the fingerprint of the one before it is stored, so a
  // save never mistakes our own previous write for an external change.
  const docxWrites = useRef<Map<string, Promise<boolean>>>(new Map());
  /** True only when the bytes reached disk and nothing was typed since they were exported; callers
   *  must not close the tab on false. */
  const onDocxSave = useCallback(
    (path: string, buffer: ArrayBuffer): Promise<boolean> => {
      const run = async (): Promise<boolean> => {
        try {
          if (await changedOnDisk(path)) {
            setConflict(path);
            return false;
          }
          if (isDiscardedDocxExport(path, buffer)) return false;
          await writeDocumentBytes(path, buffer);
          markSelfSaved(path);
          await refreshFingerprint(path);
          if (!isLatestDocxExport(path, buffer)) return false;
          removeDirtyPath(setDocxDirty, path);
          return true;
        } catch (e) {
          setError(errorMessage(e));
          return false;
        }
      };
      const write = (docxWrites.current.get(path) ?? Promise.resolve(true)).then(run);
      docxWrites.current.set(path, write);
      void write.then(() => {
        if (docxWrites.current.get(path) === write) docxWrites.current.delete(path);
      });
      return write;
    },
    [
      changedOnDisk,
      markSelfSaved,
      refreshFingerprint,
      removeDirtyPath,
      setConflict,
      setDocxDirty,
      setError,
    ],
  );

  const onDocxChange = useCallback(
    (path: string) => {
      addDirtyPath(setDocxDirty, path);
      onDirty?.(path);
    },
    [addDirtyPath, onDirty, setDocxDirty],
  );

  const onPdfDirtyChange = useCallback(
    (path: string, dirty: boolean) => {
      setPdfDirty((paths) => {
        if (dirty === paths.has(path)) return paths;
        const next = new Set(paths);
        if (dirty) next.add(path);
        else next.delete(path);
        return next;
      });
      if (dirty) onDirty?.(path);
    },
    [onDirty, setPdfDirty],
  );

  const onImageChange = useCallback(
    (path: string) => {
      addDirtyPath(setImageDirty, path);
      onDirty?.(path);
    },
    [addDirtyPath, onDirty, setImageDirty],
  );

  const clearImageDirty = useCallback(
    (path: string) => removeDirtyPath(setImageDirty, path),
    [removeDirtyPath, setImageDirty],
  );

  const restoreImageDirty = useCallback(
    (path: string) => addDirtyPath(setImageDirty, path),
    [addDirtyPath, setImageDirty],
  );

  /** `isLatest` tells whether the payload still holds every edit; when it does not, the unsaved mark
   *  stays and the result is false. */
  const writeImagePayload = useCallback(
    async (path: string, payload: ImageSavePayload, isLatest: () => boolean = () => true) => {
      await writeDocumentBytes(path, payload.buffer);
      markSelfSaved(path);
      await refreshFingerprint(path);
      if (!isLatest()) return false;
      removeDirtyPath(setImageDirty, path);
      return true;
    },
    [markSelfSaved, refreshFingerprint, removeDirtyPath, setImageDirty],
  );

  return {
    docxSaver,
    imageSaver,
    docxSaversRef,
    pdfSaversRef,
    pdfSavePlansRef,
    imageSaversRef,
    onDocxSave,
    onDocxChange,
    onPdfDirtyChange,
    onImageChange,
    clearImageDirty,
    restoreImageDirty,
    writeImagePayload,
  };
}
