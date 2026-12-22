// A PDF preview's loading, failure and password state, and the props of the viewer that draws it:
// `<AttachmentPdfViewer {...model.viewerProps} className="..." />`. Keep the viewer mounted while
// `viewerHidden` is true, so a pending unlock is not torn down.
import { type FormEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { MAX_PDF_PAGES, type PdfPasswordReason } from "../lib/attachmentPdf.js";
import { mailLabels } from "../lib/host.js";

export { PdfViewer as AttachmentPdfViewer } from "@rightkit/pdf-ui";

type PdfPasswordRequest = {
  reason: PdfPasswordReason;
  resolve: (password: string | null) => void;
};

const INITIAL_VIEW = { page: 1, fit: null, scale: 1.25 } as const;

const truncationNotice = ({ shown, total }: { shown: number; total: number }) =>
  mailLabels().previewPdfTruncated(shown, total);

export function useAttachmentPdfPreview(bytes: Uint8Array) {
  const passwordInputRef = useRef<HTMLInputElement | null>(null);
  const [loading, setLoading] = useState(true);
  const [unlocking, setUnlocking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [passwordRequest, setPasswordRequest] = useState<PdfPasswordRequest | null>(null);
  const [passwordInput, setPasswordInput] = useState("");

  // The exact bytes passed in; pdf-ui copies them before handing them to pdf.js.
  const source = useMemo(() => ({ kind: "bytes" as const, data: bytes }), [bytes]);

  // pdf-ui reloads the document when onError/onLoadingChange identities change, so keep them stable.
  const handleLoadingChange = useCallback((value: boolean) => setLoading(value), []);
  const handleError = useCallback((cause: Error) => {
    setPasswordRequest(null);
    setUnlocking(false);
    setLoading(false);
    setError(cause.message);
  }, []);
  // Resolves with the typed password, or null to give up (pdf-ui then reports a cancellation).
  const handlePassword = useCallback(
    (reason: PdfPasswordReason) =>
      new Promise<string | null>((resolve) => {
        setError(null);
        setUnlocking(false);
        setPasswordInput("");
        setPasswordRequest({ reason, resolve });
      }),
    [],
  );

  useEffect(() => {
    if (passwordRequest) passwordInputRef.current?.focus();
  }, [passwordRequest]);

  function submitPassword(event?: FormEvent) {
    event?.preventDefault();
    if (!passwordRequest || passwordInput.length === 0) return;
    const resolve = passwordRequest.resolve;
    const nextPassword = passwordInput;
    setPasswordRequest(null);
    setPasswordInput("");
    setUnlocking(true);
    resolve(nextPassword);
  }

  return {
    status: passwordRequest || !loading ? null : unlocking ? ("unlocking" as const) : ("loading" as const),
    /** The viewer's failure text; null while a password is asked for. */
    error: passwordRequest ? null : error,
    password: passwordRequest
      ? {
          reason: passwordRequest.reason,
          value: passwordInput,
          setValue: setPasswordInput,
          canSubmit: passwordInput.length > 0,
          /** Put on the password input: it is focused when the prompt appears. */
          inputRef: passwordInputRef,
          submit: submitPassword,
        }
      : null,
    viewerHidden: Boolean(passwordRequest || error),
    viewerProps: {
      source,
      initialView: INITIAL_VIEW,
      hideToolbar: true,
      maxRenderPages: MAX_PDF_PAGES,
      onPassword: handlePassword,
      onError: handleError,
      onLoadingChange: handleLoadingChange,
      truncationNotice,
    },
  };
}
