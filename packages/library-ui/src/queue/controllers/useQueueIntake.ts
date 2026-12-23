import { useCallback, useEffect, useRef } from "react";
import type { DisplayJob, MediaSpec } from "../contract.js";
import { alreadyQueuedNotice, duplicatesOf } from "../lib/alreadyQueued.js";
import { addJobsFailure, formatInvokeError } from "../lib/errorMessage.js";
import type { QueueClient } from "./queueClient.js";
import type { QueueActionLabels } from "./useQueueActions.js";

/** Base64 payload and file extension of an image data URL. */
export function pastedImageParts(dataUrl: string): { b64: string; ext: string } {
  const comma = dataUrl.indexOf(",");
  const b64 = dataUrl.slice(comma + 1);
  const ext = dataUrl.slice(5, comma).split(";")[0].split("/")[1] || "png";
  return { b64, ext };
}

/** Everything that adds sources to the queue: drop, clipboard image, submit and file picker. */
export function useQueueIntake(args: {
  client: QueueClient;
  insertJobs: (added: DisplayJob[]) => void;
  notify: (message: string | null) => void;
  reportError: (message: string) => void;
  labels: Pick<QueueActionLabels, "alreadyQueued">;
}) {
  const { insertJobs, notify, reportError } = args;
  const clientRef = useRef(args.client);
  clientRef.current = args.client;
  const labelsRef = useRef(args.labels);
  labelsRef.current = args.labels;

  // Drag-and-drop image/media files onto the window -> enqueue them.
  useEffect(() => {
    const un = clientRef.current.onDragDrop(async (e) => {
      if (e.payload.type === "drop" && e.payload.paths?.length) {
        try {
          const added = await clientRef.current.addJobs(e.payload.paths);
          insertJobs(added);
        } catch (err) {
          const failed = addJobsFailure(err);
          insertJobs(failed.accepted);
          notify(alreadyQueuedNotice(duplicatesOf(err), labelsRef.current.alreadyQueued));
          reportError(failed.message);
        }
      }
    });
    return () => {
      un.then((f) => f());
    };
  }, [insertJobs, notify, reportError]);

  // Paste an image straight from the clipboard (e.g. a Win+Shift+S screenshot) -> OCR.
  // Text pastes (links) fall through untouched so the textarea handles them.
  useEffect(() => {
    const onPaste = async (e: ClipboardEvent) => {
      const items = e.clipboardData?.items;
      if (!items) return;
      for (let i = 0; i < items.length; i++) {
        const it = items[i];
        if (it.kind === "file" && it.type.startsWith("image/")) {
          e.preventDefault();
          const file = it.getAsFile();
          if (!file) return;
          try {
            const dataUrl = await new Promise<string>((res, rej) => {
              const r = new FileReader();
              r.onload = () => res(r.result as string);
              r.onerror = () => rej(r.error);
              r.readAsDataURL(file);
            });
            const { b64, ext } = pastedImageParts(dataUrl);
            const added = await clientRef.current.addPastedImage(b64, ext);
            insertJobs(added);
          } catch (x) {
            reportError(formatInvokeError(x));
          }
          return;
        }
      }
    };
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, [insertJobs, reportError]);

  const add = useCallback(
    async (inputs: string[], media?: MediaSpec) => {
      if (!inputs.length) return false;
      try {
        const added = await clientRef.current.addJobs(inputs, media ?? null);
        insertJobs(added);
        return true;
      } catch (e) {
        const failed = addJobsFailure(e);
        insertJobs(failed.accepted);
        const duplicateNotice = alreadyQueuedNotice(duplicatesOf(e), labelsRef.current.alreadyQueued);
        notify(duplicateNotice);
        reportError(failed.message);
        // A duplicates-only paste failed nothing: its URL is already queued.
        return failed.message === "" && duplicateNotice !== null;
      }
    },
    [insertJobs, notify, reportError],
  );

  // Native file picker — choose image(s) or local media to transcribe.
  const pickFiles = useCallback(async () => {
    const paths = await clientRef.current.pickFiles();
    if (!paths?.some(Boolean)) return;
    try {
      const added = await clientRef.current.addJobs(paths);
      insertJobs(added);
    } catch (e) {
      const failed = addJobsFailure(e);
      insertJobs(failed.accepted);
      notify(alreadyQueuedNotice(duplicatesOf(e), labelsRef.current.alreadyQueued));
      reportError(failed.message);
    }
  }, [insertJobs, notify, reportError]);

  return { add, pickFiles };
}
