// The dialogs the package raises through showDialog, for a host that draws its own.
import { useCallback, useEffect, useRef, useState } from "react";
import { setDialogHandler, type DialogConfig } from "../hooks/dialog.js";
import { setDialogRequested } from "../lib/modal.js";

export interface DialogRequest extends DialogConfig {
  /** New for each request: use it as the React key so a superseding dialog starts fresh. */
  id: number;
}

/** Mount once at the app root. It is the handler of showDialog while mounted. */
export function useDialogModel() {
  const [request, setRequest] = useState<DialogRequest | null>(null);
  const pending = useRef<((value: string | null) => void) | null>(null);
  const count = useRef(0);

  /** Answer the open dialog: the typed text for a prompt, "ok" for a confirm, null when dismissed. */
  const resolve = useCallback((value: string | null) => {
    const done = pending.current;
    pending.current = null;
    setDialogRequested(false);
    setRequest(null);
    done?.(value);
  }, []);

  useEffect(() => {
    setDialogHandler((cfg) => {
      // A new dialog supersedes one still open: the old one resolves as dismissed.
      pending.current?.(null);
      setDialogRequested(true);
      setRequest({ ...cfg, id: ++count.current });
      return new Promise<string | null>((done) => {
        pending.current = done;
      });
    });
    return () => {
      setDialogHandler(null);
      resolve(null);
    };
  }, [resolve]);

  return {
    request,
    resolve,
    /** A prompt's answer. */
    submit: (value: string) => resolve(value),
    /** A confirm's yes. */
    confirm: () => resolve("ok"),
    /** Dismissed, either kind. */
    cancel: () => resolve(null),
  };
}
