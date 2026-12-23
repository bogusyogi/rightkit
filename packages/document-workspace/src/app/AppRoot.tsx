import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import {
  Onboarding,
  createNativeLegalReceiptPort,
  type LegalReceiptPort,
  type LegalStepConfig,
} from "@rightkit/onboarding";
import "@rightkit/onboarding/onboarding.css";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { isTauri } from "@rightkit/platform-ui";
import {
  LEGAL_GATE_DOCUMENTS,
  LEGAL_MATERIAL_SHA256,
  LEGAL_RECEIPT_DOCUMENTS,
  REQUIRED_LEGAL_ACCEPTANCE_VERSION,
  createOnboardingSettingsBackend,
  legalConfigured,
  legalRecordCurrent,
} from "../state/legal.js";
import { LegalReceiptProvider } from "../state/legalReceipt.js";
import { useReadyShow } from "./useReadyShow.js";
import { logError, type DiagnosticEvent } from "@rightkit/document-core/state/diagnostics";
import { getShell, nativeIpc } from "@rightkit/document-core/state/tauriBridge";
import { hostAppName } from "../appName.js";
import { workspaceConfig } from "../config.js";
import { notices } from "../notices.js";

/**
 * What the host left out of the legal configuration: `configureDocumentWorkspace({ firstRun })` (the gate's
 * copy and look) and `configureLegal({ manifest, contract })` (the documents, acceptance version and
 * material hash). Either missing means the gate cannot run, and the workspace must not open without it.
 */
export function missingLegalConfiguration(): string[] {
  const missing: string[] = [];
  if (!workspaceConfig().firstRun) missing.push("configureDocumentWorkspace({ firstRun })");
  if (!legalConfigured()) missing.push("configureLegal({ manifest, contract })");
  return missing;
}

function legalStep(): LegalStepConfig | null {
  const firstRun = workspaceConfig().firstRun;
  if (!firstRun || !legalConfigured()) return null;
  return {
    appName: hostAppName(),
    documents: LEGAL_GATE_DOCUMENTS,
    onQuit: () => void destroyWindow(),
    ...firstRun.legal,
  };
}

async function resizeWindow(width: number, height: number): Promise<void> {
  if (!isTauri()) return;
  try {
    const win = getCurrentWindow();
    await win.setSize(new LogicalSize(width, height));
    await win.center();
  } catch (error) {
    // Never swallow this silently. Tauri rejects setSize/center unless the capability grants
    // core:window:allow-set-size and allow-center — and a swallowed rejection is invisible: every
    // test passes while the real app ignores the resize and renders the gate at the full workspace
    // size. That is exactly how this shipped wrong once (2026-07-17). The reveal must still proceed,
    // so log rather than throw. logError, NOT logEvent: an event reaches the exported diagnostics
    // bundle as an anonymous info-level `renderer_event`, which is its own kind of silence.
    try {
      logError("legal-gate:resize-failed");
    } catch {
      console.error("legal-gate: window resize failed", error);
    }
  }
}

async function exitFullscreen(): Promise<void> {
  // The shell toggles fullscreen, so check the current state before requesting an exit.
  if (await getCurrentWindow().isFullscreen()) await getShell().window.do("fullscreen");
}

async function tryWindowAction(label: DiagnosticEvent, action: () => Promise<void>): Promise<void> {
  try {
    await action();
  } catch (error) {
    try {
      logError(label);
    } catch {
      console.error(`${label}: ${String(error)}`);
    }
  }
}

/** Put the first-run gate into its exact, fixed-size state before revealing the hidden window. */
async function prepareLegalGateWindow(): Promise<void> {
  if (!isTauri()) return;
  const win = getShell().window;
  // A prior native state (including macOS fullscreen) must not survive into the legal gate.
  await tryWindowAction("legal-gate:fullscreen-exit-failed", exitFullscreen);
  await tryWindowAction("legal-gate:unmaximize-failed", () => win.do("unmaximize"));
  await tryWindowAction("legal-gate:resizable-failed", () => getCurrentWindow().setResizable(false));
  await tryWindowAction("legal-gate:maximizable-failed", () => getCurrentWindow().setMaximizable(false));
  // The host may give the gate its own fixed size, independent of the workspace window's last size.
  const size = workspaceConfig().firstRun?.gateWindow;
  if (size) await resizeWindow(size.width, size.height);
}

/** Restore normal controls & maximize workspace before the accepted app shell mounts. */
async function prepareWorkspaceWindow(): Promise<void> {
  if (!isTauri()) return;
  const win = getShell().window;
  await tryWindowAction("workspace:fullscreen-exit-failed", exitFullscreen);
  await tryWindowAction("workspace:resizable-failed", () => getCurrentWindow().setResizable(true));
  await tryWindowAction("workspace:maximizable-failed", () => getCurrentWindow().setMaximizable(true));
  await tryWindowAction("workspace:maximize-failed", () => win.do("maximize"));
}

async function destroyWindow(): Promise<void> {
  if (!isTauri()) return;
  try {
    await getCurrentWindow().destroy();
  } catch {
    // Outside Tauri there is no window to destroy.
  }
}

/**
 * Shown instead of the workspace when the host did not configure the legal gate. Fails closed: the
 * workspace never opens without a gate, and nothing here lets the user past it.
 */
function LegalConfigurationMissing({ missing }: { missing: string[] }) {
  return (
    <main
      role="alert"
      data-testid="legal-configuration-missing"
      style={{ display: "grid", placeItems: "center", minHeight: "100vh", padding: 32, textAlign: "center" }}
    >
      <div style={{ maxWidth: 440, display: "grid", gap: 12 }}>
        <h1 style={{ margin: 0, fontSize: 18 }}>Legal configuration missing</h1>
        <p style={{ margin: 0 }}>
          {hostAppName()} cannot open: this build does not carry the legal terms you must accept first. Install
          the official build again, or contact support.
        </p>
        <p style={{ margin: 0, fontSize: 12, opacity: 0.7 }}>Not configured: {missing.join(", ")}</p>
        <div>
          <button type="button" onClick={() => void destroyWindow()}>
            Quit
          </button>
        </div>
      </div>
    </main>
  );
}

// The native legal receipt: the shell service reads it, checks the declaration against its own
// manifest, stamps the time and stores it. The renderer never writes a receipt.
const nativeLegalReceipt = createNativeLegalReceiptPort({
  invoke: (command, args) => nativeIpc.invoke(command, args),
});

/**
 * Top-level shell: renders the shared Right Suite legal gate (configured by the host with
 * `configureDocumentWorkspace({ firstRun })` and `configureLegal`) in place of the document workspace
 * until the native legal receipt is current, then swaps to the host's workspace (`children`, which is
 * not mounted before that). Fails closed: when either
 * configuration is missing it renders a blocking "Legal configuration missing" screen, never the
 * workspace. Owns the one call to useReadyShow() for BOTH paths, because the gate's window starts
 * hidden too.
 */
export function AppRoot({ children }: { children: ReactNode }) {
  const missing = useMemo(missingLegalConfiguration, []);
  const legal = useMemo(legalStep, []);
  // One read decides both the window state and the first render. An unreadable receipt counts as
  // none, so the gate shows (the safe failure).
  type InitialReceipt = Awaited<ReturnType<LegalReceiptPort["read"]>>;
  const initial = useMemo<Promise<InitialReceipt>>(
    () =>
      Promise.resolve()
        .then(() => nativeLegalReceipt.read())
        .catch(() => null),
    [],
  );
  // `undefined` until the read settles; the window stays hidden meanwhile.
  const [receipt, setReceipt] = useState<InitialReceipt | undefined>(undefined);
  useEffect(() => {
    let live = true;
    void initial.then((record) => {
      if (live) setReceipt(record && "current" in record ? null : record);
    });
    return () => {
      live = false;
    };
  }, [initial]);

  // Keyboard users get the focus-visible chrome (the skip link, styled under `html[data-keyboard-nav]`). The
  // first Tab sets the flag and it stays set. macOS focuses the skip link when the window activates, so it
  // only shows once Tab has actually been pressed.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Tab") document.documentElement.dataset.keyboardNav = "1";
    };
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => window.removeEventListener("keydown", onKeyDown, { capture: true });
  }, []);

  // Configure native state before reveal. The gate is fixed at the host's size; accepted/current
  // workspace launches with normal controls and maximized geometry. useReadyShow runs this once, so
  // it awaits the same read the render uses.
  const beforeShow = useCallback(async () => {
    if (!legal) return prepareLegalGateWindow();
    const record = await initial;
    if (record && "current" in record) return prepareLegalGateWindow();
    return legalRecordCurrent(record) ? prepareWorkspaceWindow() : prepareLegalGateWindow();
  }, [initial, legal]);
  useReadyShow(beforeShow);

  const onboardingSettings = useMemo(() => createOnboardingSettingsBackend(), []);
  const legalReceipt = useMemo<LegalReceiptPort>(
    () => ({
      // Onboarding needs the original receipt to distinguish re-acceptance from first assent.
      read: () => initial,
      create: async (request) => {
        // The native service stamps the time, stores the record and returns what it read back.
        const record = await nativeLegalReceipt.create?.(request);
        if (!legalRecordCurrent(record)) {
          throw new Error(notices().legalReceiptMismatch);
        }
        // Restore native controls & maximize BEFORE the swap mounts the workspace, so it never mounts in
        // fixed legal-gate state even for a single frame.
        await prepareWorkspaceWindow();
        setReceipt(record);
        return record;
      },
    }),
    [initial],
  );

  if (missing.length > 0 || !legal) {
    console.error(`@rightkit/document-workspace: legal configuration missing (${missing.join(", ")}); the workspace stays closed`);
    return <LegalConfigurationMissing missing={missing} />;
  }
  if (receipt === undefined) return null;
  if (legalRecordCurrent(receipt)) {
    return (
      <LegalReceiptProvider value={receipt}>
        {children}
      </LegalReceiptProvider>
    );
  }

  // Onboarding's legal step comes first and wraps the shared LegalGate; with no further steps,
  // accepting the receipt is the whole first run and the state swap above mounts the workspace.
  return (
    <Onboarding
      settings={onboardingSettings}
      legal={legal}
      legalReceipt={legalReceipt}
      requiredVersion={REQUIRED_LEGAL_ACCEPTANCE_VERSION}
      requiredDocumentsHash={LEGAL_MATERIAL_SHA256}
      receiptDocuments={LEGAL_RECEIPT_DOCUMENTS}
      onComplete={() => {}}
    />
  );
}
