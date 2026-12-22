import {
  useEffect,
  useLayoutEffect,
  useState,
  useSyncExternalStore,
  type ImgHTMLAttributes,
} from "react";
import { isTauri } from "@rightkit/platform-ui";
import { fetchMarkdownRemoteImage, setMarkdownRemoteImageOrigin } from "@rightkit/document-core/state/tauriBridge";

export const MARKDOWN_REMOTE_IMAGE_ATTR = "data-markdown-remote-image";

function cleanUrl(source: string): string {
  // Match the URL parser's whitespace handling before deciding which sources may reach <img>.
  let start = 0;
  let end = source.length;
  while (start < end && source.charCodeAt(start) <= 0x20) start += 1;
  while (end > start && source.charCodeAt(end - 1) <= 0x20) end -= 1;
  return source.slice(start, end).replace(/[\t\r\n]/g, "");
}

export function isMarkdownRemoteImage(source: string): boolean {
  return /^(?:https?:|[/\\]{2})/i.test(cleanUrl(source));
}

export function markdownRemoteImageUrl(source: string): URL | null {
  const value = cleanUrl(source);
  try {
    const url = /^[\\/]{2}/.test(value) ? new URL(`https:${value}`) : new URL(value);
    if (!/^https?:$/.test(url.protocol) || !url.hostname || url.username || url.password) return null;
    url.hash = "";
    return url;
  } catch {
    return null;
  }
}

interface OriginGrant {
  displayed: Set<{ url: string; src: string }>;
  ready: Promise<boolean>;
  requests: Map<string, Promise<string | null>>;
}

interface ImageSession {
  id: string;
  path: string;
  origins: Map<string, OriginGrant>;
  pending: number;
  /** Requests queued for a fetch slot, resumed in arrival order. */
  waiting: Array<() => void>;
}

const MAX_PENDING_REMOTE_IMAGES = 32;

// ProseMirror image node views have their own React roots. Share only the selected pane's
// permission with them, keyed by its path and a fresh session on every activation.
let currentSession: ImageSession | null = null;
let revision = 0;
let permissionChanges: Promise<unknown> = Promise.resolve();
const listeners = new Set<() => void>();

function publish() {
  revision += 1;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function changePermission(session: ImageSession, origin: string | null, allowed: boolean) {
  // IPC completion order must match the user's clicks and pane lifecycle, even if the user
  // switches tabs while a grant is pending.
  const change = permissionChanges.then(() =>
    setMarkdownRemoteImageOrigin(session.path, session.id, origin, allowed),
  );
  permissionChanges = change.catch(() => undefined);
  return change;
}

function retireSession(session: ImageSession) {
  if (currentSession === session) currentSession = null;
  if (session.origins.size > 0) void changePermission(session, null, false).catch(() => undefined);
  session.origins.clear();
  publish();
}

export function useMarkdownRemoteImageSession(path: string | undefined, active: boolean) {
  useLayoutEffect(() => {
    if (!path || !active || !isTauri()) return;
    if (currentSession) retireSession(currentSession);
    const session: ImageSession = {
      id: crypto.randomUUID(),
      path,
      origins: new Map(),
      pending: 0,
      waiting: [],
    };
    currentSession = session;
    publish();
    return () => retireSession(session);
  }, [path, active]);
}

function toggleOrigin(session: ImageSession, origin: string) {
  if (currentSession !== session) return;
  if (session.origins.delete(origin)) {
    void changePermission(session, origin, false).catch(() => undefined);
    publish();
    return;
  }
  const grant: OriginGrant = {
    displayed: new Set(),
    requests: new Map(),
    ready: changePermission(session, origin, true).then(() => true, () => false),
  };
  session.origins.set(origin, grant);
  publish();
}

function acquireRemoteImageSlot(session: ImageSession): Promise<void> {
  if (session.pending < MAX_PENDING_REMOTE_IMAGES) {
    session.pending += 1;
    return Promise.resolve();
  }
  return new Promise<void>((resolve) => session.waiting.push(() => resolve()));
}

function releaseRemoteImageSlot(session: ImageSession) {
  session.pending -= 1;
  const next = session.waiting.shift();
  if (next) {
    session.pending += 1;
    next();
  }
}

function loadRemoteImage(session: ImageSession, grant: OriginGrant, origin: string, url: string) {
  const inFlight = grant.requests.get(url);
  if (inFlight) return inFlight;
  const request = acquireRemoteImageSlot(session)
    .then(() => grant.ready)
    .then(async (allowed) => {
      if (!allowed || currentSession !== session || session.origins.get(origin) !== grant) return null;
      const image = await fetchMarkdownRemoteImage(session.path, session.id, url);
      return image ? `data:${image.mime};base64,${image.base64}` : null;
    })
    .catch(() => null)
    .finally(() => {
      grant.requests.delete(url);
      releaseRemoteImageSlot(session);
    });
  grant.requests.set(url, request);
  return request;
}

export function captureDisplayedMarkdownImages(documentPath: string | undefined) {
  const session = currentSession;
  if (!session || session.path !== documentPath) return undefined;

  const capturedRevision = revision;
  const isCurrent = () => currentSession === session && revision === capturedRevision;
  return {
    isCurrent,
    get(source: string) {
      if (!isCurrent()) return undefined;
      const url = markdownRemoteImageUrl(source);
      const grant = url && session.origins.get(url.origin);
      if (!url || !grant) return undefined;
      for (const image of grant.displayed) {
        if (image.url === url.href) return image.src;
      }
      return undefined;
    },
  };
}

export function MarkdownRemoteImage({
  source,
  documentPath,
  exportMode = false,
  ...imageProps
}: Omit<ImgHTMLAttributes<HTMLImageElement>, "src" | "srcSet"> & {
  source: string;
  documentPath?: string;
  exportMode?: boolean;
}) {
  useSyncExternalStore(subscribe, () => revision, () => 0);
  const session = !exportMode && currentSession?.path === documentPath ? currentSession : null;
  const url = markdownRemoteImageUrl(source);
  const origin = url?.origin;
  const requestUrl = url?.href;
  const grant = origin && session ? session.origins.get(origin) : undefined;
  const [result, setResult] = useState<{ grant: OriginGrant; url: string; src: string | null }>();

  useEffect(() => {
    setResult(undefined);
    if (!session || !grant || !origin || !requestUrl) return;
    let cancelled = false;
    void loadRemoteImage(session, grant, origin, requestUrl).then((src) => {
      if (!cancelled) setResult({ grant, url: requestUrl, src });
    });
    return () => {
      cancelled = true;
    };
  }, [session, grant, origin, requestUrl]);

  const loaded = result && result.grant === grant && result.url === requestUrl ? result : undefined;
  const [displayed, setDisplayed] = useState<typeof result>();
  useLayoutEffect(() => {
    if (!grant || !loaded?.src || displayed !== loaded) return;
    const image = { url: loaded.url, src: loaded.src };
    grant.displayed.add(image);
    return () => {
      grant.displayed.delete(image);
    };
  }, [displayed, grant, loaded]);

  const alt = imageProps.alt || "Remote image";
  if (exportMode) {
    return (
      <span
        {...{ [MARKDOWN_REMOTE_IMAGE_ATTR]: source }}
        data-image-alt={imageProps.alt ?? ""}
        title={imageProps.title}
        className={imageProps.className}
      >
        {alt}
      </span>
    );
  }
  let status = alt;
  if (grant) status = loaded ? "Image unavailable" : "Loading image…";

  return (
    <span className="inline-flex max-w-full flex-wrap items-center gap-1">
      {loaded?.src ? (
        <img
          {...imageProps}
          key={loaded.url}
          src={loaded.src}
          onLoad={(event) => {
            setDisplayed(loaded);
            imageProps.onLoad?.(event);
          }}
          onError={(event) => {
            setDisplayed(undefined);
            imageProps.onError?.(event);
          }}
        />
      ) : (
        <span title={imageProps.title}>{status}</span>
      )}
      {session && origin && (
        <button
          type="button"
          data-vr-remote-image-control=""
          title={grant ? undefined : "Load PNG and JPEG images for this document"}
          className="max-w-full break-all rounded border border-line bg-panel-2 px-1.5 py-0.5 text-xs text-muted hover:text-paper"
          onClick={(event) => {
            event.stopPropagation();
            toggleOrigin(session, origin);
          }}
        >
          {grant ? `Block images from ${origin}` : `Allow images from ${origin}`}
        </button>
      )}
    </span>
  );
}
