import { useState } from "react";
import {
  clearAllDiagnostics,
  collectDiagnosticsText,
  getDiagnostics,
} from "@rightkit/document-core/state/diagnostics";
import { useSettings } from "@rightkit/document-core/settings/settings";
import { writeClipboardText } from "@rightkit/document-core/state/tauriBridge";
import { workspaceConfig } from "../../config.js";

/** The words of the support message; the host supplies them. */
export interface DiagnosticsMail {
  subject: string;
  /** Body when the log reached the clipboard. */
  copiedBody: string;
  /** Body when it could not be copied. */
  failedBody: string;
}

export function useDiagnosticsSectionModel() {
  const { settings } = useSettings();
  const [log, setLog] = useState(() => getDiagnostics());
  const [copied, setCopied] = useState<"" | "copied" | "failed">("");

  const refresh = () => setLog(getDiagnostics());
  const copyLog = async (): Promise<boolean> => {
    let ok = false;
    try {
      await writeClipboardText(await collectDiagnosticsText());
      ok = true;
    } catch {
      ok = false;
    }
    setCopied(ok ? "copied" : "failed");
    setTimeout(() => setCopied(""), 1800);
    return ok;
  };
  const supportEmail = workspaceConfig().supportEmail;
  const emailLog = async (mail: DiagnosticsMail) => {
    if (!supportEmail) return;
    const copiedOk = await copyLog();
    const subject = encodeURIComponent(mail.subject);
    const body = encodeURIComponent(copiedOk ? mail.copiedBody : mail.failedBody);
    window.location.href = `mailto:${supportEmail}?subject=${subject}&body=${body}`;
  };
  const clear = async () => {
    try {
      await clearAllDiagnostics();
    } catch {
      // The log stays on screen when erasure failed, so the failure is visible to the user.
    }
    refresh();
  };

  return {
    enabled: settings.diagnostics !== false,
    /** Newest first. */
    entries: [...log].reverse(),
    copied,
    supportEmail,
    refresh,
    copyLog,
    emailLog,
    clear,
  };
}
