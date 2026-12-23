import { useState } from "react";
import { drainSessionSaves } from "../../app/useDocumentRuntimeEffects.js";
import { purgeUserPaths, writeClipboardText } from "@rightkit/document-core/state/tauriBridge";
import { clearAllDiagnostics, collectDiagnosticsText } from "@rightkit/document-core/state/diagnostics";
import { clearRecentUrls } from "@rightkit/document-core/state/recentUrls";

export function usePrivacySectionModel({
  onHistoryPurged,
  onPurgeSettled,
}: {
  onHistoryPurged?: () => void;
  /** The host words the notice for a cleared or a failed history purge. */
  onPurgeSettled: (cleared: boolean) => void;
}) {
  const [cleared, setCleared] = useState(false);
  const [copied, setCopied] = useState(false);
  const [confirmPurge, setConfirmPurge] = useState(false);
  const [purging, setPurging] = useState(false);
  const runPurge = async () => {
    setPurging(true);
    try {
      await drainSessionSaves();
      await purgeUserPaths();
      clearRecentUrls();
      onHistoryPurged?.();
      onPurgeSettled(true);
    } catch {
      onPurgeSettled(false);
    } finally {
      setPurging(false);
      setConfirmPurge(false);
    }
  };
  const copyLog = () => {
    void collectDiagnosticsText()
      .then((text) => writeClipboardText(text))
      .then(() => setCopied(true))
      .catch(() => {
        // Clipboard access is permission-gated; leaving the log on screen is sufficient.
      });
  };
  const clearLog = () => {
    void clearAllDiagnostics()
      .then(() => setCleared(true))
      .catch(() => setCleared(false));
  };

  return { cleared, copied, confirmPurge, setConfirmPurge, purging, runPurge, copyLog, clearLog };
}
