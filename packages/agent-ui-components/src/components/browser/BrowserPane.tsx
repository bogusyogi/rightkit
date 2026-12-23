// BrowserPane — owned by the D15 shared-browser lease surface.
// Renders URL bar, navigation controls, screenshot preview, console/errors,
// pause/take-control, viewport + zoom, dev servers, and the structured
// annotation flow. The pane composes `useBrowserWorkspace` + the store.
// The pane is intentionally self-contained: the desktop shell mounts it
// inside the right-side pane rail, no central/AppBody/TitleBar edits.

import { ActionDialog, Select } from "@rightkit/react-shell/react";
import Icon from "@rightkit/agent-ui-core/components/Icon";
import { type UseBrowserWorkspaceOptions } from "@rightkit/agent-ui-hooks/hooks/browser/useBrowserWorkspace";
import { screenshotPointLocator, useBrowserPane } from "./useBrowserPane.js";

export interface BrowserPaneLook {
  root?: string;
  header?: string;
  navButton?: string;
  goButton?: string;
  emptyMark?: string;
  emptyTitle?: string;
  emptyHint?: string;
  emptyTitleText?: string;
  emptyHintText?: string;
  consoleList?: string;
  annotationTarget?: string;
  annotationSubmit?: string;
  annotationChip?: string;
}

const defaultLook = {
  root: "flex min-h-0 flex-col overflow-hidden rounded-xl border border-token-border bg-token-bg",
  header: "flex flex-none items-center gap-1.5 border-b border-token-border p-2",
  navButton: "rounded-md px-2 py-1 text-token-muted hover:bg-token-hover disabled:opacity-40",
  goButton: "rounded-md bg-token-accent px-3 py-1.5 text-sm font-semibold text-token-bg disabled:opacity-50",
  emptyMark: "",
  emptyTitle: "text-sm font-semibold",
  emptyHint: "mt-1 text-xs text-token-muted",
  emptyTitleText: "Start browsing",
  emptyHintText: "Enter a URL to open a page.",
  consoleList: "max-h-32 space-y-1 overflow-auto font-mono text-[11px]",
  annotationTarget: "font-mono text-[10px] text-token-muted",
  annotationSubmit: "rounded-md bg-token-accent px-3 py-1 text-token-bg disabled:opacity-50",
  annotationChip: "rounded border border-token-border px-2 py-0.5",
};

export interface BrowserPaneProps extends UseBrowserWorkspaceOptions {
  className?: string;
  look?: BrowserPaneLook;
}

export function BrowserPane(props: BrowserPaneProps) {
  const look = { ...defaultLook, ...props.look };
  const {
    loading,
    summary,
    screenshot,
    errors,
    consoleRows,
    consoleLines,
    devServers,
    networkEntries,
    actionLogLen,
    annotations,
    lastError,
    ws,
    url,
    setUrl,
    selectedSession,
    setSelectedSession,
    note,
    setNote,
    annotationLocator,
    setAnnotationLocator,
    viewportWidth,
    setViewportWidth,
    viewportHeight,
    setViewportHeight,
    zoom,
    setZoom,
    profileKind,
    setProfileKind,
    profileLabel,
    setProfileLabel,
    profileShareConfirmOpen,
    setProfileShareConfirmOpen,
    profileSharePending,
    profileShareError,
    setProfileShareError,
    host,
    setHost,
    hostDecision,
    setHostDecision,
    liveSession,
    humanLease,
    onOpen,
    onReload,
    moveHistory,
    onScreenshot,
    onAnnotate,
    applyViewport,
    applyZoom,
    applyProfile,
    confirmProfileShare,
  } = useBrowserPane({ ...props, profileShareFailed: "Browser profile could not be shared" });

  return (
    <div
      className={`${look.root} ${props.className ?? ""}`}
      data-testid="browser-pane"
    >
      <header className={look.header}>
        <button
          type="button"
          aria-label="Back"
          className={look.navButton}
          disabled={!selectedSession || loading}
          onClick={() => void moveHistory("back")}
        >
          ←
        </button>
        <button
          type="button"
          aria-label="Forward"
          className={look.navButton}
          disabled={!selectedSession || loading}
          onClick={() => void moveHistory("forward")}
        >
          →
        </button>
        <button
          type="button"
          aria-label="Reload"
          className={look.navButton}
          disabled={!selectedSession || loading}
          onClick={() => void onReload()}
        >
          ↻
        </button>
        <div className="flex min-w-0 flex-1 items-center rounded-lg border border-token-border bg-token-surface px-2">
          <input
            aria-label="URL"
            className="min-w-0 flex-1 bg-transparent px-1 py-1.5 text-sm outline-none"
            placeholder="Enter a URL"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void onOpen();
            }}
          />
        </div>
        <button
          type="button"
          className={look.goButton}
          disabled={loading || !url.trim()}
          onClick={() => void onOpen()}
        >
          {selectedSession ? "Go" : "Open"}
        </button>
        {summary && summary.sessions.length > 1 ? (
          <Select
            label="Browser session"
            value={selectedSession ?? ""}
            onChange={(value) => setSelectedSession(value || null)}
            options={[
              { value: "", label: "Choose session" },
              ...summary.sessions.map((s) => ({
                value: s.sessionId,
                label: s.title || s.url || s.sessionId,
              })),
            ]}
          />
        ) : null}
      </header>

      {lastError ? (
        <div
          className="mx-2 mt-2 flex-none rounded-lg border border-token-border bg-token-bg p-3 text-sm"
          role="alert"
        >
          <p className="font-semibold">Browser needs attention</p>
          <p className="mt-0.5 text-xs text-token-muted">{lastError}</p>
          <button
            type="button"
            className="mt-2 rounded-md border border-token-border px-2 py-1 text-xs"
            disabled={!url.trim() || loading}
            onClick={() => void onOpen()}
          >
            Retry
          </button>
        </div>
      ) : null}

      <section className="min-h-0 flex-1 overflow-auto" aria-label="Preview">
        {liveSession ? (
          <div
            className="flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-token-border px-3 py-1.5 text-xs text-token-muted"
            aria-live="polite"
            aria-atomic="true"
            data-testid="browser-lease-strip"
          >
            <span>
              {liveSession.mode === "visible"
                ? "Visible BrowserSession"
                : "Headless BrowserSession"}
            </span>
            <span>·</span>
            <span>{humanLease ? "You control this session" : "Runtime controls this session"}</span>
            {liveSession.controlLease ? (
              <span>· lease {liveSession.controlLease.generation}</span>
            ) : null}
          </div>
        ) : null}
        {screenshot ? (
          <button
            type="button"
            aria-label="Select a screenshot point to annotate"
            className="block w-full cursor-crosshair bg-black/10 p-0"
            onClick={(event) => {
              setAnnotationLocator(
                screenshotPointLocator(event, event.currentTarget.getBoundingClientRect(), screenshot),
              );
            }}
          >
            <img
              alt={`browser screenshot of ${screenshot.url || (selectedSession ?? "")}`}
              src={`data:${screenshot.mime};base64,${screenshot.dataBase64}`}
              className="block max-h-[480px] w-full object-contain"
            />
          </button>
        ) : (
          <div className="grid h-full min-h-56 place-items-center p-6 text-center">
            <div>
              {look.emptyMark ? (
                <span className={look.emptyMark}>
                  <Icon name="browser" size={30} />
                </span>
              ) : null}
              <p className={look.emptyTitle}>{look.emptyTitleText}</p>
              <p className={look.emptyHint}>{look.emptyHintText}</p>
              {devServers.length > 0 ? (
                <div className="mt-3 flex flex-wrap justify-center gap-2">
                  {devServers.map((server) => (
                    <button
                      key={`${server.port}:${server.url}`}
                      type="button"
                      className="rounded-md border border-token-border px-2 py-1 text-xs"
                      onClick={() => setUrl(server.url)}
                    >
                      Open :{server.port}
                    </button>
                  ))}
                </div>
              ) : null}
            </div>
          </div>
        )}
      </section>

      <details
        className="mx-2 mb-2 flex-none rounded-lg border border-token-border bg-token-bg"
        data-testid="browser-advanced-controls"
      >
        <summary className="cursor-pointer px-3 py-2 text-sm font-medium">
          Advanced controls
        </summary>
        <div className="grid gap-3 border-t border-token-border p-3 text-xs">
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              className="rounded-md border border-token-border px-2 py-1"
              disabled={!selectedSession || loading}
              onClick={() => void onScreenshot()}
            >
              Capture visual
            </button>
            <button
              type="button"
              className="rounded-md border border-token-border px-2 py-1"
              disabled={loading}
              onClick={summary?.paused ? ws.resume : ws.pause}
            >
              {summary?.paused ? "Resume automation" : "Pause automation"}
            </button>
            <button
              type="button"
              className="rounded-md border border-token-border px-2 py-1"
              disabled={!selectedSession || loading}
              onClick={() => selectedSession && void ws.close(selectedSession)}
            >
              Close BrowserSession
            </button>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-semibold">Viewport</span>
            <input
              aria-label="Viewport width"
              className="w-16 rounded-md border border-token-border bg-token-bg px-2 py-1"
              value={viewportWidth}
              onChange={(e) => setViewportWidth(e.target.value)}
              inputMode="numeric"
            />
            <span>×</span>
            <input
              aria-label="Viewport height"
              className="w-16 rounded-md border border-token-border bg-token-bg px-2 py-1"
              value={viewportHeight}
              onChange={(e) => setViewportHeight(e.target.value)}
              inputMode="numeric"
            />
            <button
              type="button"
              className="rounded-md border border-token-border px-2 py-1"
              disabled={loading}
              onClick={() => void applyViewport()}
            >
              Apply
            </button>
            <label className="ml-auto flex items-center gap-1">
              Zoom{" "}
              <input
                aria-label="Zoom"
                className="w-12 rounded-md border border-token-border bg-token-bg px-1 py-1"
                value={zoom}
                onChange={(e) => setZoom(e.target.value)}
                inputMode="decimal"
              />
            </label>
            <button
              type="button"
              className="rounded-md border border-token-border px-2 py-1"
              disabled={loading}
              onClick={() => void applyZoom()}
            >
              Set
            </button>
          </div>
          <div className="grid gap-2 rounded-lg border border-token-border p-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-semibold">Profile</span>
              <Select value={profileKind} options={[{ value: "ephemeral", label: "Ephemeral" }, { value: "named_shared", label: "Named shared" }]} onChange={(value) => setProfileKind(value as "ephemeral" | "named_shared")} label="Browser profile" className="rounded-md border border-token-border bg-token-bg px-2 py-1" />
              <input
                aria-label="Profile label"
                className="min-w-0 flex-1 rounded-md border border-token-border bg-token-bg px-2 py-1"
                placeholder="Profile label"
                value={profileLabel}
                onChange={(e) => setProfileLabel(e.target.value)}
              />
              <button
                type="button"
                className="rounded-md border border-token-border px-2 py-1"
                disabled={loading || (profileKind === "named_shared" && !profileLabel.trim())}
                onClick={() => void applyProfile()}
              >
                Save profile
              </button>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-semibold">Host access</span>
              <input
                aria-label="Host"
                className="min-w-0 flex-1 rounded-md border border-token-border bg-token-bg px-2 py-1"
                placeholder="example.com"
                value={host}
                onChange={(e) => setHost(e.target.value)}
              />
              <Select value={hostDecision} options={[{ value: "ask", label: "Ask" }, { value: "allow", label: "Allow" }, { value: "block", label: "Block" }]} onChange={(value) => setHostDecision(value as "allow" | "ask" | "block")} label="Host decision" className="rounded-md border border-token-border bg-token-bg px-2 py-1" />
              <button
                type="button"
                className="rounded-md border border-token-border px-2 py-1"
                disabled={!host.trim() || loading}
                onClick={() => void ws.setHostPolicy(host.trim(), hostDecision)}
              >
                Save rule
              </button>
            </div>
          </div>
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              className="rounded-md border border-token-border px-2 py-1"
              disabled={loading}
              onClick={ws.takeControl}
            >
              Take control
            </button>
            <button
              type="button"
              className="rounded-md border border-token-border px-2 py-1"
              disabled={loading}
              onClick={ws.releaseControl}
            >
              Release control
            </button>
          </div>
        </div>
      </details>

      <details
        className="mx-2 mb-2 flex-none rounded-lg border border-token-border bg-token-bg"
        data-testid="browser-diagnostics"
      >
        <summary className="cursor-pointer px-3 py-2 text-sm font-medium">
          Signals &amp; annotations{" "}
          <span className="ml-1 text-xs font-normal text-token-muted">
            {errors.length} errors · {consoleLines.length} console · {annotations.length} notes
          </span>
        </summary>
        <div className="grid gap-3 border-t border-token-border p-3 text-xs">
          <div>
            <div className="mb-1 flex items-center gap-2">
              <h3 className="font-semibold">Console</h3>
              <button
                type="button"
                className="ml-auto rounded-md border border-token-border px-2 py-0.5"
                disabled={!selectedSession || loading}
                onClick={() => selectedSession && void ws.refreshSignals(selectedSession)}
              >
                Refresh
              </button>
            </div>
            <ul className={look.consoleList}>
              {consoleRows.map(({ line, key }) => (
                <li key={key}>
                  <span className="text-token-muted">[{line.level}]</span> {line.text}
                </li>
              ))}
              {consoleLines.length === 0 ? (
                <li className="text-token-muted">No console output captured.</li>
              ) : null}
            </ul>
          </div>
          <div>
            <h3 className="mb-1 font-semibold">Errors</h3>
            <ul className="max-h-32 space-y-1 overflow-auto">
              {errors.map((e) => (
                <li key={`${e.level}:${e.text}`}>
                  <span className="text-token-accent">[{e.level}]</span> {e.text}
                </li>
              ))}
              {errors.length === 0 ? (
                <li className="text-token-muted">No errors captured.</li>
              ) : null}
            </ul>
          </div>
          <div className="grid gap-2">
            <h3 className="font-semibold">Send an annotation</h3>
            <textarea
              aria-label="Annotation note"
              className="w-full rounded-md border border-token-border bg-token-bg p-2"
              rows={2}
              placeholder="Describe what the agent should inspect"
              value={note}
              onChange={(e) => setNote(e.target.value)}
            />
            {annotationLocator ? (
              <p className={look.annotationTarget}>target {annotationLocator}</p>
            ) : null}
            <div className="flex items-center gap-2">
              <button
                type="button"
                className={look.annotationSubmit}
                disabled={!selectedSession || !note.trim()}
                onClick={() => void onAnnotate()}
              >
                Send note
              </button>
              <span className="text-token-muted">
                {networkEntries.length} network · {actionLogLen} actions
              </span>
            </div>
            <ul className="space-y-1">
              {annotations.map((a) => (
                <li key={a.id} className="flex items-center gap-2">
                  <span className="truncate flex-1">{a.note}</span>
                  <button
                    type="button"
                    className={look.annotationChip}
                    onClick={() => ws.sendAnnotation(a.id)}
                  >
                    Send
                  </button>
                </li>
              ))}
            </ul>
          </div>
        </div>
      </details>
      {profileShareConfirmOpen ? (
        <ActionDialog
          title="Share browser profile with this workspace?"
          description={`The “${profileLabel.trim()}” profile may include signed-in site state. Browser automation in this workspace will use it.`}
          role="alertdialog"
          dismissible={!profileSharePending}
          onClose={() => {
            setProfileShareError(null);
            setProfileShareConfirmOpen(false);
          }}
          actions={[
            {
              id: "cancel",
              label: "Cancel",
              autoFocus: true,
              disabled: profileSharePending,
              onClick: () => {
                setProfileShareError(null);
                setProfileShareConfirmOpen(false);
              },
            },
            {
              id: "confirm",
              label: "Share profile",
              variant: "primary",
              disabled: profileSharePending,
              onClick: () => void confirmProfileShare(),
            },
          ]}
        >
          {profileShareError ? (
            <p role="alert" className="rk-modal__error">
              {profileShareError}
            </p>
          ) : null}
        </ActionDialog>
      ) : null}
    </div>
  );
}
