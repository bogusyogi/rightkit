import type { ErrorInfo, ReactNode } from "react";
import { WarningCircle } from "@phosphor-icons/react/dist/icons/WarningCircle";
import { ErrorBoundary as ShellErrorBoundary } from "@rightkit/react-shell/react";
import { logError } from "@rightkit/document-core/state/diagnostics";
import { hostAppName } from "../appName.js";
import { documentEvent } from "@rightkit/document-core/host";
import "../styles/start.css";

interface Props {
  children: ReactNode;
  label?: string;
  /** The shell boundary clears a shown error when this value changes. */
  resetKey?: string;
  /** Path of the document tab this boundary guards; enables the "Close tab" action. */
  closeTabPath?: string;
}

/** the host app crash screen over the shell's boundary (`resetKey`, reset, `onError`). */
export function ErrorBoundary({ children, label, resetKey, closeTabPath }: Props) {
  const name = label ?? hostAppName();
  const report = (error: Error, info: ErrorInfo) => {
    console.error(`${hostAppName()} render error`, { label, error, info });
    // Static label only — no message, stack or paths — so a crash actually reaches the local
    // diagnostics log instead of vanishing (this boundary previously only reached `console.error`,
    // invisible to anyone not watching devtools at the moment it happened).
    logError("react:boundary");
  };

  return (
    <ShellErrorBoundary
      label={name}
      resetKey={resetKey}
      onError={report}
      fallback={(_error, reset) => (
        <div className="flex h-full min-h-0 items-center justify-center bg-ink p-6">
          <div role="alert" className="vr-error-card">
            <WarningCircle size={36} weight="regular" aria-hidden className="vr-error-icon" />
            <p className="vr-error-title">Something went wrong in {name}</p>
            <p className="vr-error-text">
              This view couldn&apos;t be displayed, and your unsaved changes and file are untouched.
            </p>
            <div className="vr-error-actions">
              <button
                type="button"
                aria-label={`Reload ${name}`}
                onClick={reset}
                className="vr-press vr-focus rounded bg-copper/20 px-3 py-1.5 font-sans text-chrome-sm text-copper-hi hover:bg-copper/30"
              >
                Reload
              </button>
              {closeTabPath ? (
                <button
                  type="button"
                  aria-label="Close tab"
                  onClick={() =>
                    window.dispatchEvent(
                      new CustomEvent(documentEvent("close-tab"), { detail: { path: closeTabPath } }),
                    )
                  }
                  className="vr-press vr-focus rounded px-3 py-1.5 font-sans text-chrome-sm text-muted hover:bg-ink/40 hover:text-paper"
                >
                  Close tab
                </button>
              ) : null}
            </div>
          </div>
        </div>
      )}
    >
      {children}
    </ShellErrorBoundary>
  );
}
