import { EmptyState } from "@rightkit/react-shell/react";
import type { ReactNode } from "react";
import { useState } from "react";
import { ActionDialog } from "@rightkit/react-shell/react";
import Icon from "@rightkit/agent-ui-core/components/Icon";
import usePersistentTerminal from "../hooks/usePersistentTerminal.js";
import { selectTerminalProcess } from "../hooks/useTerminalPaneLayout.js";
import type { DaemonConfig, ExecutionProcessRow } from "@rightkit/agent-ui-core/lib/types";
import type { ProjectContext } from "@rightkit/agent-ui-core/lib/terminal/suggest/suggestionEngine";
import { useTerminalOverlay } from "../hooks/useTerminalOverlay.js";
import { useTerminalSlotRef } from "./terminalSlot.js";

const DEFAULT_SLOT_CLASS = "relative flex min-h-0 min-w-0 flex-1 flex-col";

/** Layout anchor. The persistent terminal never moves the daemon-owned surface. */
export function TerminalSlot({ className = DEFAULT_SLOT_CLASS }: { className?: string }) {
  const ref = useTerminalSlotRef();
  return <div className={className} data-terminal-slot="" ref={ref} />;
}

export interface PersistentTerminalProps {
  config: DaemonConfig | null;
  sessionId: string | null;
  workspaceRoot: string;
  projectContext?: ProjectContext | null;
  history?: string[];
  onAddSelectionToChat?: (text: string, label?: string) => void;
  className?: string;
  emptyState?: ReactNode;
}

/**
 * Keep-alive terminal projection. The overlay follows its slot while hidden,
 * preserving the mounted renderer and the daemon-owned process/scrollback.
 */
export function PersistentTerminal({
  config,
  sessionId,
  workspaceRoot,
  projectContext = null,
  history = [],
  onAddSelectionToChat,
  className = "",
  emptyState,
}: PersistentTerminalProps) {
  const [stopCandidate, setStopCandidate] = useState<ExecutionProcessRow | null>(null);
  const terminal = usePersistentTerminal({ config, sessionId, workspaceRoot });
  const selectedProcess = selectTerminalProcess(terminal.processes, terminal.selectedProcessId);

  const { mounted, visible, style, suggestions, ghostSuggestion, ghostHostRef, addSelection } =
    useTerminalOverlay({
      terminal,
      ready: Boolean(config && sessionId),
      projectContext,
      history,
      onAddSelectionToChat,
      selectionLabel: "Terminal output",
    });

  const send = () => void terminal.sendInput();

  return (
    <div
      aria-hidden={!visible}
      className={className}
      data-persistent-terminal=""
      style={style}
    >
      {mounted ? (
        <section data-testid="persistent-terminal-surface" className="flex min-h-0 min-w-0 flex-1 flex-col" aria-label="Persistent terminal">
          <header className="flex items-center justify-between gap-3 border-b border-line px-4 py-3">
            <div className="min-w-0">
              <div className="flex items-center gap-2 text-[13px] font-semibold text-text">
                <Icon name="terminal" size={14} />
                <span>Terminal</span>
              </div>
              <div className="mt-1 truncate text-[11px] text-text-3" title={workspaceRoot}>
                {workspaceRoot || "Choose a workspace"}
              </div>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              {onAddSelectionToChat ? (
                <button type="button" className="rounded-lg border border-line px-2 py-1 text-[11px] text-text-2" onClick={addSelection}>
                  Add selection
                </button>
              ) : null}
              <button type="button" className="inline-flex h-8 items-center gap-1 rounded-lg border border-accent/40 bg-accent/10 px-2 text-[11px] font-semibold text-accent disabled:opacity-45" disabled={!sessionId || terminal.actionPending === "create"} onClick={() => void terminal.createTerminal()}>
                <Icon name="plus" size={12} />
                {terminal.actionPending === "create" ? "Opening" : "Open terminal"}
              </button>
              <button type="button" aria-label="Refresh terminal processes" className="grid h-8 w-8 place-items-center rounded-lg border border-line text-text-2" onClick={() => void terminal.refresh()}>
                <Icon name="refresh" size={13} />
              </button>
            </div>
          </header>
          {terminal.error ? <div role="alert" className="border-b border-danger/30 bg-danger/10 px-4 py-2 text-[12px] text-danger">Terminal service: {terminal.error}</div> : null}
          {terminal.processes.length > 0 ? (
            <nav className="flex gap-2 overflow-x-auto border-b border-line px-4 py-2" aria-label="Terminal processes">
              {terminal.processes.map((process) => (
                <button key={process.id} type="button" className={`max-w-56 shrink-0 truncate rounded border px-2 py-1 text-left text-[11px] ${process.id === selectedProcess?.id ? "border-accent/50 bg-accent/10 text-text" : "border-line text-text-2"}`} title={process.command} onClick={() => terminal.selectProcess(process.id)}>
                  {process.command} · {process.statusLabel}
                </button>
              ))}
            </nav>
          ) : null}
          <div className="min-h-0 flex-1 overflow-auto bg-bg px-4 py-3">
            {selectedProcess ? (
              <pre className="m-0 whitespace-pre-wrap font-mono text-[12px] leading-6 text-text-2">
                {terminal.logs?.output || (terminal.loading ? "Loading terminal output..." : "(no output yet)")}
              </pre>
            ) : emptyState ?? (
              <EmptyState icon={<Icon name="terminal" size={18} />} title="No terminal session yet">{"Open a terminal to keep its process and scrollback available while this surface is hidden."}</EmptyState>
            )}
          </div>
          <footer className="border-t border-line bg-panel px-4 py-3">
            <nav className="mb-2 flex gap-2 overflow-x-auto" aria-label="Terminal suggestions">
              {suggestions.slice(0, 5).map((suggestion) => (
                <button key={suggestion.text} type="button" className="shrink-0 rounded border border-line bg-bg px-2 py-1 text-left text-[11px] text-text-2" onClick={() => terminal.setInput(suggestion.text)}>
                  <span className="font-mono">{suggestion.text}</span>
                  {suggestion.badge ? <span className="ml-2 text-text-3">{suggestion.badge}</span> : null}
                </button>
              ))}
            </nav>
            <div ref={ghostHostRef} data-terminal-ghost-host="" className="relative flex items-end gap-2">
              <label className="min-w-0 flex-1 text-[11px] text-text-3">
                Send input
                <input
                  className="mt-1 h-10 w-full rounded-lg border border-line bg-bg px-3 font-mono text-[12px] text-text outline-none"
                  value={terminal.input}
                  placeholder={selectedProcess ? "Type a shell command and press Enter" : "Open a process first"}
                  disabled={!selectedProcess || terminal.actionPending === `stdin:${selectedProcess.id}`}
                  onChange={(event) => terminal.setInput(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Tab" && ghostSuggestion) {
                      event.preventDefault();
                      terminal.setInput(terminal.input + ghostSuggestion);
                    } else if (event.key === "Enter") {
                      event.preventDefault();
                      send();
                    }
                  }}
                />
              </label>
              <button type="button" aria-label="Send terminal input" className="h-10 shrink-0 rounded-lg border border-accent/40 bg-accent/10 px-3 text-[12px] font-semibold text-accent disabled:opacity-45" disabled={!selectedProcess || !terminal.input.length} onClick={send}>
                <Icon name="send" size={13} />
              </button>
            </div>
          </footer>
          {selectedProcess ? (
            <button type="button" className="absolute right-4 top-16 rounded border border-line bg-panel px-2 py-1 text-[11px] text-text-2" disabled={Boolean(terminal.actionPending)} onClick={() => setStopCandidate(selectedProcess)}>
              Stop
            </button>
          ) : null}
        </section>
      ) : null}
      {stopCandidate ? (
        <ActionDialog
          title="Stop terminal process?"
          description={`Stop “${stopCandidate.command}”. Running work may be interrupted.`}
          role="alertdialog"
          dismissible={terminal.actionPending !== `kill:${stopCandidate.id}`}
          onClose={() => setStopCandidate(null)}
          actions={[
            {
              id: "cancel",
              label: "Cancel",
              autoFocus: true,
              disabled: terminal.actionPending === `kill:${stopCandidate.id}`,
              onClick: () => setStopCandidate(null),
            },
            {
              id: "confirm",
              label: "Stop process",
              variant: "danger",
              disabled: terminal.actionPending === `kill:${stopCandidate.id}`,
              onClick: () => {
                void terminal.stopProcess(stopCandidate.id);
                setStopCandidate(null);
              },
            },
          ]}
        />
      ) : null}
    </div>
  );
}

export default PersistentTerminal;
