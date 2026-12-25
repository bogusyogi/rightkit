import { useCallback, useRef, useState } from "react";
import type { JobInfo } from "../contract.js";
import { formatInvokeError } from "../lib/errorMessage.js";

export interface JobSignInClient {
  signIn: (platform: string, url: string) => Promise<unknown>;
  importAuthCookies: (platform: string, cookiesText: string) => Promise<unknown>;
  importAuthFromBrowser: (platform: string, browser: string) => Promise<unknown>;
  openAuthUrlInBrowser: (platform: string, browser: string, url: string) => Promise<unknown>;
}

/** The browsers cookies can be imported from, in the order offered; the first is the default. The host words them. */
export const SIGN_IN_BROWSERS = ["edge", "chrome", "firefox", "brave"] as const;
export type SignInBrowser = (typeof SIGN_IN_BROWSERS)[number];

/** Opens the sign-in a job asks for, without the rest of the cookie controls; a job that asks for none is left alone. */
export function openJobSignIn(
  client: Pick<JobSignInClient, "signIn">,
  job: Pick<JobInfo, "needs_auth" | "input">,
  onError: (message: string) => void,
): void {
  if (!job.needs_auth) return;
  client.signIn(job.needs_auth, job.input).catch((e) => onError(formatInvokeError(e)));
}

/** Whether the engine takes imported cookies for what a job needs. It names the platform ("Instagram"). */
export function takesImportedCookies(needsAuth: string | null | undefined): boolean {
  return needsAuth?.toLowerCase() === "instagram";
}

/** Sign-in and cookie import for a job that needs authentication. */
export function useJobSignIn(args: {
  client: JobSignInClient;
  job: JobInfo;
  onRetryAfterSignin: (job: JobInfo, options?: { skipExport?: boolean }) => void;
  onError: (message: string) => void;
}) {
  const { job, onRetryAfterSignin, onError } = args;
  const clientRef = useRef(args.client);
  clientRef.current = args.client;
  const [cookieText, setCookieText] = useState("");
  const [importing, setImporting] = useState(false);
  const [browserChoice, setBrowserChoice] = useState<string>(SIGN_IN_BROWSERS[0]);
  const [browserImporting, setBrowserImporting] = useState(false);

  const openSignin = useCallback(() => {
    if (!job.needs_auth) return;
    clientRef.current.signIn(job.needs_auth, job.input).catch((e) => onError(String(e)));
  }, [job.input, job.needs_auth, onError]);

  const importCookiesAndRetry = useCallback(async () => {
    if (!job.needs_auth) return;
    setImporting(true);
    try {
      await clientRef.current.importAuthCookies(job.needs_auth, cookieText);
      setCookieText("");
      await onRetryAfterSignin(job, { skipExport: true });
    } catch (e) {
      onError(String(e));
    } finally {
      setImporting(false);
    }
  }, [cookieText, job, onError, onRetryAfterSignin]);

  const importBrowserCookiesAndRetry = useCallback(async () => {
    if (!job.needs_auth) return;
    setBrowserImporting(true);
    try {
      await clientRef.current.importAuthFromBrowser(job.needs_auth, browserChoice);
      await onRetryAfterSignin(job, { skipExport: true });
    } catch (e) {
      onError(String(e));
    } finally {
      setBrowserImporting(false);
    }
  }, [browserChoice, job, onError, onRetryAfterSignin]);

  const openSelectedBrowser = useCallback(() => {
    if (!job.needs_auth) return;
    clientRef.current
      .openAuthUrlInBrowser(job.needs_auth, browserChoice, job.input)
      .catch((e) => onError(String(e)));
  }, [browserChoice, job.input, job.needs_auth, onError]);

  return {
    /** The engine takes imported cookies for this platform only; show the import controls on it. */
    canImportCookies: takesImportedCookies(job.needs_auth),
    cookieText,
    setCookieText,
    importing,
    browserChoice,
    setBrowserChoice,
    browserImporting,
    openSignin,
    importCookiesAndRetry,
    importBrowserCookiesAndRetry,
    openSelectedBrowser,
  };
}
