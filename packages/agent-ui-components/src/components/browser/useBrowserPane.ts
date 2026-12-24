import { useEffect, useMemo, useRef, useState } from "react";
import {
  browserErrorMessage,
  useBrowserWorkspace,
  type UseBrowserWorkspaceOptions,
} from "@rightkit/agent-ui-hooks/hooks/browser/useBrowserWorkspace";
import { useBrowserWorkspaceStore } from "@rightkit/agent-ui-core/state/browserStore";
import { setVisibleInterval } from "@rightkit/agent-ui-core/lib/visibleInterval";

export interface UseBrowserPaneOptions extends UseBrowserWorkspaceOptions {
  /** Shown when sharing a named profile fails without an error message. */
  profileShareFailed?: string;
}

/**
 * What the pane's controls may do: an address opens only when nothing is loading, a session is acted on only when one
 * is selected and nothing is loading, and the automation control does the opposite of the current state.
 */
export function browserControls({
  url,
  selectedSession,
  loading,
  paused,
}: {
  url: string;
  selectedSession: string | null;
  loading: boolean;
  paused: boolean | undefined;
}) {
  return {
    canOpen: !loading && Boolean(url.trim()),
    canActOnSession: Boolean(selectedSession) && !loading,
    automationAction: paused ? ("resume" as const) : ("pause" as const),
  };
}

/** Browser pane behaviour: lease-aware session selection, navigation, annotations, viewport and profile. */
export function useBrowserPane(options: UseBrowserPaneOptions) {
  const { profileShareFailed = "Profile could not be shared", ...props } = options;
  const ws = useBrowserWorkspace(props);
  const summary = useBrowserWorkspaceStore((s) => s.summary);
  const screenshot = useBrowserWorkspaceStore((s) => s.screenshot);
  const errors = useBrowserWorkspaceStore((s) => s.errors);
  const consoleLines = useBrowserWorkspaceStore((s) => s.console);
  const devServers = useBrowserWorkspaceStore((s) => s.devServers);
  const networkEntries = useBrowserWorkspaceStore((s) => s.networkEntries);
  const actionLogLen = useBrowserWorkspaceStore((s) => s.actionLogLen);
  const annotations = useBrowserWorkspaceStore((s) => s.annotations);
  const loading = useBrowserWorkspaceStore((s) => s.loading);
  const lastError = useBrowserWorkspaceStore((s) => s.lastError);
  const resetBrowserStore = useBrowserWorkspaceStore((s) => s.reset);
  const clearScreenshot = useBrowserWorkspaceStore((s) => s.setScreenshot);
  const consoleRows = useMemo(() => {
    const occurrences = new Map<string, number>();
    return consoleLines.map((line) => {
      const base = `${line.level}:${line.text}`;
      const occurrence = (occurrences.get(base) ?? 0) + 1;
      occurrences.set(base, occurrence);
      return { line, key: `${base}:${occurrence}` };
    });
  }, [consoleLines]);

  const [url, setUrl] = useState("");
  const [selectedSession, setSelectedSession] = useState<string | null>(null);
  const [note, setNote] = useState("");
  const [annotationLocator, setAnnotationLocator] = useState<string | undefined>();
  const [viewportWidth, setViewportWidth] = useState("1280");
  const [viewportHeight, setViewportHeight] = useState("800");
  const [zoom, setZoom] = useState("1");
  const [profileKind, setProfileKind] = useState<"ephemeral" | "named_shared">("ephemeral");
  const [profileLabel, setProfileLabel] = useState("");
  const [profileShareConfirmOpen, setProfileShareConfirmOpen] = useState(false);
  const [profileSharePending, setProfileSharePending] = useState(false);
  const [profileShareError, setProfileShareError] = useState<string | null>(null);
  const [host, setHost] = useState("");
  const [hostDecision, setHostDecision] = useState<"allow" | "ask" | "block">("ask");
  const hostSessionId = props.sessionId;
  const liveSession = summary?.sessions.find((session) => session.sessionId === selectedSession);
  const humanLease = liveSession?.controlLease?.owner === "workspace-user";
  const [actionError, setActionError] = useState<string | null>(null);
  const hostRef = useRef(hostSessionId);
  hostRef.current = hostSessionId;

  // What the address field was last given. Other text in it is the user's and is not overwritten.
  const shownAddress = useRef<{ session: string | null; url: string }>({ session: null, url: "" });

  useEffect(() => {
    void hostSessionId;
    resetBrowserStore();
    setSelectedSession(null);
    setUrl("");
    setAnnotationLocator(undefined);
    setActionError(null);
  }, [hostSessionId, resetBrowserStore]);

  useEffect(() => {
    void ws.refresh();
    void ws.refreshAnnotations().catch(() => undefined);
  }, [ws.refresh, ws.refreshAnnotations]);

  useEffect(() => {
    if (summary) {
      const selectionStillExists = summary.sessions.some(
        (session) => session.sessionId === selectedSession,
      );
      if (!selectionStillExists) {
        setSelectedSession(summary.sessions[0]?.sessionId ?? null);
      }
    }
  }, [selectedSession, summary]);

  // Each poll brings a new summary. A field follows only a value that changed, so typing stays.
  const viewport = summary?.viewport;
  useEffect(() => {
    if (viewport?.width == null) return;
    setViewportWidth(String(viewport.width));
    setViewportHeight(String(viewport.height));
  }, [viewport?.width, viewport?.height]);

  useEffect(() => {
    if (summary?.profileKind === undefined) return;
    setProfileKind(summary.profileKind);
    setProfileLabel(summary.profileLabel ?? "");
  }, [summary?.profileKind, summary?.profileLabel]);

  useEffect(() => {
    if (!selectedSession) return;
    clearScreenshot(null);
    void Promise.all([ws.screenshot(selectedSession), ws.refreshSignals(selectedSession)]).catch(
      () => undefined,
    );
  }, [clearScreenshot, selectedSession, ws.refreshSignals, ws.screenshot]);

  useEffect(() => {
    if (!selectedSession || !humanLease) return;
    void ws.refreshLive(selectedSession);
    return setVisibleInterval(() => void ws.refreshLive(selectedSession), 750);
  }, [humanLease, selectedSession, ws.refreshLive]);

  const activeUrl = liveSession?.url;
  useEffect(() => {
    if (!selectedSession || activeUrl === undefined) return;
    const shown = shownAddress.current;
    shownAddress.current = { session: selectedSession, url: activeUrl };
    setUrl((current) =>
      shown.session !== selectedSession || current === shown.url || current === "" ? activeUrl : current,
    );
  }, [selectedSession, activeUrl]);

  const activeZoom = liveSession?.zoom;
  useEffect(() => {
    if (activeZoom != null) setZoom(String(activeZoom));
  }, [selectedSession, activeZoom]);

  const { canOpen, canActOnSession, automationAction } = browserControls({
    url,
    selectedSession,
    loading,
    paused: summary?.paused,
  });

  const onOpen = async () => {
    // Sent, so no longer an unsent edit: the address the page ends up at replaces it.
    shownAddress.current = { ...shownAddress.current, url };
    if (selectedSession) {
      await ws.navigate(selectedSession, url.trim());
      await ws.refresh();
      await ws.screenshot(selectedSession);
      await ws.refreshSignals(selectedSession);
    } else {
      const out = await ws.open(url.trim());
      setSelectedSession(out.sessionId);
      await ws.screenshot(out.sessionId);
      await ws.refreshSignals(out.sessionId);
    }
  };

  const onReload = async () => {
    if (!selectedSession) return;
    await ws.reload(selectedSession);
    await ws.screenshot(selectedSession);
    await ws.refreshSignals(selectedSession);
  };

  const moveHistory = async (direction: "back" | "forward") => {
    if (!selectedSession) return;
    shownAddress.current = { ...shownAddress.current, url };
    await ws[direction](selectedSession);
    await ws.refresh();
    await ws.screenshot(selectedSession);
    await ws.refreshSignals(selectedSession);
  };

  const onScreenshot = async () => {
    if (!selectedSession) return;
    await ws.screenshot(selectedSession);
  };

  const onAnnotate = async () => {
    if (!selectedSession) return;
    await ws.createAnnotation({
      atMs: Date.now(),
      locator: annotationLocator,
      viewport: summary?.viewport ?? undefined,
      screenshotBase64: screenshot?.dataBase64 ?? undefined,
      note,
    });
    setNote("");
    setAnnotationLocator(undefined);
  };

  const applyViewport = async () => {
    const width = Number(viewportWidth);
    const height = Number(viewportHeight);
    if (!Number.isFinite(width) || !Number.isFinite(height) || width < 320 || height < 240) return;
    await ws.setViewport({
      width,
      height,
      deviceScaleFactor: summary?.viewport?.deviceScaleFactor ?? 1,
    });
  };

  const applyZoom = async () => {
    const next = Number(zoom);
    if (!Number.isFinite(next)) return;
    await ws.setZoom(next);
    await ws.refresh();
  };

  const applyProfile = async () => {
    if (profileKind === "named_shared") {
      if (!profileLabel.trim()) return;
      setProfileShareError(null);
      setProfileShareConfirmOpen(true);
      return;
    }
    await ws.setProfile(profileKind, profileLabel.trim() || undefined);
  };

  const confirmProfileShare = async () => {
    if (profileSharePending) return;
    setProfileSharePending(true);
    setProfileShareError(null);
    try {
      await ws.setProfile("named_shared", profileLabel.trim());
      setProfileShareConfirmOpen(false);
    } catch (error) {
      setProfileShareError(
        error instanceof Error ? error.message : profileShareFailed,
      );
    } finally {
      setProfileSharePending(false);
    }
  };

  const cancelProfileShare = () => {
    setProfileShareError(null);
    setProfileShareConfirmOpen(false);
  };

  // The host calls these with `void`. A refusal is kept here: the next poll clears the store's error.
  const reported = <A extends unknown[]>(run: (...args: A) => Promise<unknown>) =>
    async (...args: A): Promise<void> => {
      const host = hostSessionId;
      setActionError(null);
      try {
        await run(...args);
      } catch (error) {
        // A refusal that arrives after a chat switch belongs to the chat that asked.
        if (hostRef.current === host) setActionError(browserErrorMessage(error));
      }
    };

  const setHostPolicy = reported(ws.setHostPolicy);
  const pause = reported(() => ws.pause());
  const resume = reported(() => ws.resume());
  const close = reported(ws.close);
  const refreshSignals = reported(ws.refreshSignals);
  const open = reported(onOpen);

  return {
    canOpen,
    canActOnSession,
    automationAction,
    toggleAutomation: () => (automationAction === "resume" ? resume() : pause()),
    closeSelected: async () => {
      if (selectedSession) await close(selectedSession);
    },
    refreshSelectedSignals: async () => {
      if (selectedSession) await refreshSignals(selectedSession);
    },
    canSaveProfile: !loading && !(profileKind === "named_shared" && !profileLabel.trim()),
    canSaveHostRule: Boolean(host.trim()) && !loading,
    saveHostRule: () => setHostPolicy(host.trim(), hostDecision),
    canSendNote: Boolean(selectedSession) && Boolean(note.trim()),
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
    lastError: actionError ?? lastError,
    ws: {
      ...ws,
      close,
      pause,
      resume,
      takeControl: reported(() => ws.takeControl()),
      releaseControl: reported(() => ws.releaseControl()),
      setHostPolicy,
      sendAnnotation: reported(ws.sendAnnotation),
      refreshSignals,
    },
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
    profileSharePending,
    profileShareError,
    cancelProfileShare,
    host,
    setHost,
    hostDecision,
    setHostDecision,
    liveSession,
    humanLease,
    /** The address field's Enter and the open button obey the same rule. */
    onOpen: async () => {
      if (canOpen) await open();
    },
    onReload: reported(onReload),
    moveHistory: reported(moveHistory),
    onScreenshot: reported(onScreenshot),
    onAnnotate: reported(onAnnotate),
    applyViewport: reported(applyViewport),
    applyZoom: reported(applyZoom),
    applyProfile: reported(applyProfile),
    confirmProfileShare,
  };
}

/** A browser session is listed by its title, else its address, else its id. */
export function browserSessionLabel(session: { sessionId: string; title?: string | null; url?: string | null }): string {
  return session.title || session.url || session.sessionId;
}

export function screenshotPointLocator(
  pointer: { detail: number; clientX: number; clientY: number },
  bounds: { left: number; top: number; width: number; height: number },
  image: { width: number; height: number },
): string {
  const keyboard = pointer.detail === 0;
  const x = keyboard
    ? Math.round(image.width / 2)
    : Math.round(((pointer.clientX - bounds.left) / bounds.width) * image.width);
  const y = keyboard
    ? Math.round(image.height / 2)
    : Math.round(((pointer.clientY - bounds.top) / bounds.height) * image.height);
  return `viewport:${x},${y}`;
}
