import { useState } from "react";
import { toast } from "@rightkit/platform-ui/headless";
import { drainSessionSaves } from "../../app/useDocumentRuntimeEffects.js";
import { ActionDialog, Toggle } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "@rightkit/settings-ui";
import { DIALOG_SLOTS, cancelAction, dangerAction } from "@rightkit/document-core/app/chrome";
import { purgeUserPaths } from "@rightkit/document-core/state/tauriBridge";
import { clearAllDiagnostics, collectDiagnosticsText } from "@rightkit/document-core/state/diagnostics";
import { clearRecentUrls } from "@rightkit/document-core/state/recentUrls";
import { useSettings } from "@rightkit/document-core/settings/settings";
import { writeClipboardText } from "@rightkit/document-core/state/tauriBridge";
import { hostAppName } from "../../appName.js";

export function PrivacySection({ onHistoryPurged }: { onHistoryPurged?: () => void } = {}) {
  const { settings, update } = useSettings();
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
      toast("History cleared", "success");
    } catch {
      toast("Couldn't clear history", "error");
    } finally {
      setPurging(false);
      setConfirmPurge(false);
    }
  };
  return (
    <>
      <SettingsGroup>
        <SettingRow
          label="Session restore"
          description="Reopen file-backed tabs from the previous desktop session. Untitled scratch notes are still saved locally as drafts."
        >
          <Toggle
            label="Session restore"
            checked={settings.restoreSession}
            onChange={(restoreSession) => update({ restoreSession })}
          />
        </SettingRow>
        <SettingRow
          label="Diagnostic log"
          description={`${hostAppName()} keeps a small local log of loads, document timings, and errors to help diagnose a crash or stuck launch. It is stored only on this device and is never sent anywhere.`}
        >
          <Toggle
            label="Diagnostic log"
            checked={settings.diagnostics}
            onChange={(diagnostics) => update({ diagnostics })}
          />
        </SettingRow>
        <SettingRow label="Stored data" stacked>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => {
                void collectDiagnosticsText()
                  .then((text) => writeClipboardText(text))
                  .then(() => setCopied(true))
                  .catch(() => {
                    // Clipboard access is permission-gated; leaving the log on screen is sufficient.
                  });
              }}
              className="vr-press vr-focus rounded border border-line px-3 py-1.5 font-sans text-xs text-muted hover:border-copper hover:text-copper-hi"
            >
              Copy diagnostic log
            </button>
            <button
              type="button"
              onClick={() => {
                void clearAllDiagnostics()
                  .then(() => setCleared(true))
                  .catch(() => setCleared(false));
              }}
              className="vr-press vr-focus rounded border border-line px-3 py-1.5 font-sans text-xs text-muted hover:border-copper hover:text-copper-hi"
            >
              Clear diagnostic log
            </button>
            <button
              type="button"
              onClick={() => setConfirmPurge(true)}
              className="vr-press vr-focus rounded border border-line px-3 py-1.5 font-sans text-xs text-muted hover:border-danger/60 hover:text-paper"
            >
              Clear all history
            </button>
            {copied && <span className="text-xs text-copper-hi">Copied</span>}
            {cleared && <span className="text-xs text-copper-hi">Cleared</span>}
          </div>
        </SettingRow>
      </SettingsGroup>
      {confirmPurge && (
        <ActionDialog
          title="Clear all history?"
          ariaLabel="Clear all history?"
          description="This removes recent files, the saved open-tab session and pinned files. Your settings are not changed."
          onClose={() => setConfirmPurge(false)}
          width={440}
          role="alertdialog"
          slots={DIALOG_SLOTS}
          actions={[
            cancelAction(() => setConfirmPurge(false)),
            { ...dangerAction("Clear history", () => void runPurge()), disabled: purging },
          ]}
        />
      )}
    </>
  );
}
