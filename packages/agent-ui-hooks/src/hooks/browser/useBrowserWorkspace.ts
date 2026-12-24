import { useCallback, useMemo, useRef } from "react";
import {
  createBrowserWorkspaceClient,
  type BrowserWorkspaceClient,
} from "@rightkit/agent-ui-core/lib/daemon/browserWorkspace";
import { useBrowserWorkspaceStore } from "@rightkit/agent-ui-core/state/browserStore";
import type {
  BrowserAnnotation,
  BrowserProfileKind,
  HostPolicyDecision,
  ViewportInfo,
} from "@rightkit/agent-ui-core/types/browserWorkspace";

export interface UseBrowserWorkspaceOptions {
  baseUrl: string;
  token: string;
  sessionId: string;
}

export interface UseBrowserWorkspace {
  client: BrowserWorkspaceClient;
  refresh: () => Promise<void>;
  open: (url: string, name?: string) => Promise<{ sessionId: string }>;
  close: (browserSessionId: string) => Promise<void>;
  navigate: (browserSessionId: string, url: string) => Promise<void>;
  reload: (browserSessionId: string) => Promise<void>;
  back: (browserSessionId: string) => Promise<void>;
  forward: (browserSessionId: string) => Promise<void>;
  setViewport: (viewport: ViewportInfo) => Promise<void>;
  setZoom: (zoom: number) => Promise<void>;
  screenshot: (browserSessionId: string) => Promise<void>;
  pause: () => Promise<void>;
  resume: () => Promise<void>;
  takeControl: () => Promise<void>;
  releaseControl: () => Promise<void>;
  setHostPolicy: (host: string, decision: HostPolicyDecision) => Promise<void>;
  setProfile: (kind: BrowserProfileKind, label?: string) => Promise<void>;
  createAnnotation: (ann: BrowserAnnotation) => Promise<void>;
  sendAnnotation: (annId: string) => Promise<void>;
  refreshAnnotations: () => Promise<void>;
  refreshSignals: (browserSessionId: string) => Promise<void>;
  refreshLive: (browserSessionId: string) => Promise<void>;
}

/** A failed browser request in words for the pane. */
export function browserErrorMessage(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return /needs the user's approval in this permission mode/i.test(message)
    ? "This session's permission mode asks before each browser action, and this panel cannot ask yet. Only Full access lets this panel use the browser today."
    : message;
}

export function useBrowserWorkspace(opts: UseBrowserWorkspaceOptions): UseBrowserWorkspace {
  const activeSessionId = useRef(opts.sessionId);
  const summaryRequest = useRef(0);
  const screenshotRequest = useRef(0);
  const signalsRequest = useRef(0);
  const annotationsRequest = useRef(0);
  const liveRefreshInFlight = useRef<{ key: string; promise: Promise<void> } | null>(null);
  activeSessionId.current = opts.sessionId;
  const client = useMemo(
    () => createBrowserWorkspaceClient({ baseUrl: opts.baseUrl, token: opts.token }),
    [opts.baseUrl, opts.token],
  );

  const setSummary = useBrowserWorkspaceStore((s) => s.setSummary);
  const setLoading = useBrowserWorkspaceStore((s) => s.setLoading);
  const setError = useBrowserWorkspaceStore((s) => s.setError);
  const reportLoadError = useCallback(
    (e: unknown) => {
      const message = e instanceof Error ? e.message : String(e);
      if (/session not found/i.test(message)) return;
      setError(browserErrorMessage(e));
    },
    [setError],
  );
  const reportAndThrow = useCallback(
    (error: unknown): never => {
      reportLoadError(error);
      throw error;
    },
    [reportLoadError],
  );
  const setScreenshot = useBrowserWorkspaceStore((s) => s.setScreenshot);
  const setAnnotations = useBrowserWorkspaceStore((s) => s.setAnnotations);
  const upsertAnnotation = useBrowserWorkspaceStore((s) => s.upsertAnnotation);
  const setConsole = useBrowserWorkspaceStore((s) => s.setConsole);
  const setErrors = useBrowserWorkspaceStore((s) => s.setErrors);
  const setDevServers = useBrowserWorkspaceStore((s) => s.setDevServers);
  const setNetworkEntries = useBrowserWorkspaceStore((s) => s.setNetworkEntries);
  const setActionLogLen = useBrowserWorkspaceStore((s) => s.setActionLogLen);

  const refresh = useCallback(async () => {
    const requestedSessionId = opts.sessionId;
    const requestId = ++summaryRequest.current;
    setLoading(true);
    setError(null);
    try {
      const s = await client.getWorkspace(requestedSessionId);
      if (activeSessionId.current !== requestedSessionId || summaryRequest.current !== requestId) {
        return;
      }
      setSummary(s);
    } catch (e) {
      if (activeSessionId.current !== requestedSessionId || summaryRequest.current !== requestId) {
        return;
      }
      reportLoadError(e);
    } finally {
      if (activeSessionId.current === requestedSessionId && summaryRequest.current === requestId) {
        setLoading(false);
      }
    }
  }, [client, opts.sessionId, setSummary, setLoading, setError, reportLoadError]);

  const open = useCallback(
    async (url: string, name?: string) => {
      setError(null);
      const out = await client.openSession(opts.sessionId, url, name).catch(reportAndThrow);
      await refresh();
      return out;
    },
    [client, opts.sessionId, refresh, setError, reportAndThrow],
  );

  const close = useCallback(
    async (browserSessionId: string) => {
      setError(null);
      await client.closeSession(opts.sessionId, browserSessionId);
      await refresh();
    },
    [client, opts.sessionId, refresh, setError],
  );

  const navigate = useCallback(
    async (browserSessionId: string, url: string) => {
      setError(null);
      await client.navigate(opts.sessionId, browserSessionId, url).catch(reportAndThrow);
    },
    [client, opts.sessionId, setError, reportAndThrow],
  );

  const reload = useCallback(
    async (browserSessionId: string) => {
      setError(null);
      await client.reload(opts.sessionId, browserSessionId).catch(reportAndThrow);
    },
    [client, opts.sessionId, setError, reportAndThrow],
  );

  const back = useCallback(
    async (browserSessionId: string) => {
      setError(null);
      await client.back(opts.sessionId, browserSessionId).catch(reportAndThrow);
    },
    [client, opts.sessionId, setError, reportAndThrow],
  );

  const forward = useCallback(
    async (browserSessionId: string) => {
      setError(null);
      await client.forward(opts.sessionId, browserSessionId).catch(reportAndThrow);
    },
    [client, opts.sessionId, setError, reportAndThrow],
  );

  const setViewport = useCallback(
    async (viewport: ViewportInfo) => {
      setError(null);
      await client.setViewport(opts.sessionId, viewport);
      await refresh();
    },
    [client, opts.sessionId, refresh, setError],
  );

  const setZoom = useCallback(
    async (zoom: number) => {
      setError(null);
      await client.setZoom(opts.sessionId, zoom);
      await refresh();
    },
    [client, opts.sessionId, refresh, setError],
  );

  const screenshot = useCallback(
    async (browserSessionId: string) => {
      const requestedSessionId = opts.sessionId;
      const requestId = ++screenshotRequest.current;
      setError(null);
      try {
        const env = await client.screenshot(requestedSessionId, browserSessionId);
        if (
          activeSessionId.current !== requestedSessionId ||
          screenshotRequest.current !== requestId
        ) {
          return;
        }
        setScreenshot(env);
      } catch (e) {
        if (
          activeSessionId.current === requestedSessionId &&
          screenshotRequest.current === requestId
        ) {
          reportLoadError(e);
        }
        throw e;
      }
    },
    [client, opts.sessionId, setError, setScreenshot, reportLoadError],
  );

  const pause = useCallback(async () => {
    setError(null);
    await client.pause(opts.sessionId);
    await refresh();
  }, [client, opts.sessionId, refresh, setError]);

  const resume = useCallback(async () => {
    setError(null);
    await client.resume(opts.sessionId);
    await refresh();
  }, [client, opts.sessionId, refresh, setError]);

  const takeControl = useCallback(async () => {
    setError(null);
    await client.takeControl(opts.sessionId);
    await refresh();
  }, [client, opts.sessionId, refresh, setError]);

  const releaseControl = useCallback(async () => {
    setError(null);
    await client.releaseControl(opts.sessionId);
    await refresh();
  }, [client, opts.sessionId, refresh, setError]);

  const setHostPolicy = useCallback(
    async (host: string, decision: HostPolicyDecision) => {
      setError(null);
      await client.setHostPolicy(opts.sessionId, host, decision);
    },
    [client, opts.sessionId, setError],
  );

  const setProfile = useCallback(
    async (kind: BrowserProfileKind, label?: string) => {
      setError(null);
      await client.setProfile(opts.sessionId, kind, label);
      await refresh();
    },
    [client, opts.sessionId, refresh, setError],
  );

  const createAnnotation = useCallback(
    async (ann: BrowserAnnotation) => {
      const requestedSessionId = opts.sessionId;
      setError(null);
      const stored = await client.createAnnotation(requestedSessionId, ann);
      if (activeSessionId.current !== requestedSessionId) return;
      upsertAnnotation(stored);
    },
    [client, opts.sessionId, setError, upsertAnnotation],
  );

  const refreshAnnotations = useCallback(async () => {
    const requestedSessionId = opts.sessionId;
    const requestId = ++annotationsRequest.current;
    setError(null);
    try {
      const out = await client.listAnnotations(requestedSessionId);
      if (
        activeSessionId.current !== requestedSessionId ||
        annotationsRequest.current !== requestId
      ) {
        return;
      }
      setAnnotations(out.annotations);
    } catch (e) {
      if (
        activeSessionId.current === requestedSessionId &&
        annotationsRequest.current === requestId
      ) {
        reportLoadError(e);
      }
      throw e;
    }
  }, [client, opts.sessionId, setError, setAnnotations, reportLoadError]);

  const refreshSignals = useCallback(
    async (browserSessionId: string) => {
      const requestedSessionId = opts.sessionId;
      const requestId = ++signalsRequest.current;
      setError(null);
      try {
        const [consoleResult, errorsResult, networkResult, devServersResult, actionLogResult] =
          await Promise.all([
            client.console(requestedSessionId, browserSessionId),
            client.errors(requestedSessionId, browserSessionId),
            client.network(requestedSessionId),
            client.devServers(requestedSessionId),
            client.actionLog(requestedSessionId),
          ]);
        if (
          activeSessionId.current !== requestedSessionId ||
          signalsRequest.current !== requestId
        ) {
          return;
        }
        setConsole(
          consoleResult.lines.map((line) => {
            const match = /^\[([^\]]+)\]\s*(.*)$/.exec(line);
            return { level: match?.[1] ?? "log", text: match?.[2] ?? line };
          }),
        );
        setErrors(errorsResult.errors);
        setNetworkEntries(networkResult.entries);
        setDevServers(devServersResult.servers);
        setActionLogLen(actionLogResult.actionLogLen);
      } catch (e) {
        if (
          activeSessionId.current === requestedSessionId &&
          signalsRequest.current === requestId
        ) {
          reportLoadError(e);
        }
        throw e;
      }
    },
    [
      client,
      opts.sessionId,
      setActionLogLen,
      setConsole,
      setDevServers,
      setError,
      setErrors,
      setNetworkEntries,
      reportLoadError,
    ],
  );

  const refreshLive = useCallback(
    async (browserSessionId: string) => {
      const key = `${opts.sessionId}:${browserSessionId}`;
      const previous = liveRefreshInFlight.current;
      if (previous?.key === key) {
        await previous.promise;
        return;
      }

      const promise = (async () => {
        try {
          await Promise.all([
            screenshot(browserSessionId),
            refreshSignals(browserSessionId),
            refresh(),
          ]);
        } catch (e) {
          if (activeSessionId.current === opts.sessionId) {
            reportLoadError(e);
          }
        }
      })();
      liveRefreshInFlight.current = { key, promise };
      try {
        await promise;
      } finally {
        if (liveRefreshInFlight.current?.promise === promise) {
          liveRefreshInFlight.current = null;
        }
      }
    },
    [opts.sessionId, refresh, refreshSignals, screenshot, reportLoadError],
  );

  const sendAnnotation = useCallback(
    async (annId: string) => {
      setError(null);
      await client.sendAnnotation(opts.sessionId, annId);
      await refreshAnnotations();
    },
    [client, opts.sessionId, refreshAnnotations, setError],
  );

  return {
    client,
    refresh,
    open,
    close,
    navigate,
    reload,
    back,
    forward,
    setViewport,
    setZoom,
    screenshot,
    pause,
    resume,
    takeControl,
    releaseControl,
    setHostPolicy,
    setProfile,
    createAnnotation,
    sendAnnotation,
    refreshAnnotations,
    refreshSignals,
    refreshLive,
  };
}
