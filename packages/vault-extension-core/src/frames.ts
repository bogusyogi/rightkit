// Pure rules about WHERE a fill may go and whether the place is still the same. No browser API: the background reads the
// browser's own report of a frame into a FrameSnapshot and these functions decide. The extension only PROPOSES an origin;
// the engine and the native host decide with the strict matcher (rightkit-password-vault origin rules). Everything here is
// stricter-or-equal on purpose and never looser than what the host would accept.

export interface FrameSnapshot {
  tabId: number;
  frameId: number;
  parentFrameId: number;
  documentId: string | null;
  documentLifecycle: string | null;
  url: string;
  errorOccurred: boolean;
}

export type OriginProposal = { ok: true; origin: string } | { ok: false; reason: string };

const IPV4 = /^\d{1,3}(\.\d{1,3}){3}$/;

// The origin this extension would propose to the host for a URL the browser reported. https only, no userinfo, no IP
// literal, a real host name. Anything else is refused here so the host never sees it.
export function proposeOrigin(url: string): OriginProposal {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return { ok: false, reason: "bad_url" };
  }
  if (parsed.protocol !== "https:") return { ok: false, reason: "insecure_page" };
  if (parsed.username !== "" || parsed.password !== "") return { ok: false, reason: "userinfo" };
  const host = parsed.hostname;
  if (host === "" || host.startsWith("[") || host.includes(":") || IPV4.test(host)) {
    return { ok: false, reason: "ip_literal" };
  }
  if (parsed.origin === "null") return { ok: false, reason: "opaque_origin" };
  return { ok: true, origin: parsed.origin };
}

export interface FillTarget {
  tabId: number;
  frameId: number;
  documentId: string;
  origin: string;
  topOrigin: string;
  topDocumentId: string;
}

export type TargetVerdict = { ok: true; target: FillTarget } | { ok: false; reason: string };

// Where a fill may go: the top frame, or a frame whose own origin AND every ancestor's origin equal the top origin
// exactly (same scheme, host and port). `ancestors` are the frames from the target's parent up to the top frame.
// A cross-origin frame anywhere in the chain, an inactive or errored document, or a missing document id: refused.
// (The native host 0.1.0 serves frame 0 only and refuses any other frame id; the background passes frame 0 until it
// does. The rule is kept here, and tested, so that widening it later cannot widen it past the same-origin chain.)
export function checkFillFrame(top: FrameSnapshot, target: FrameSnapshot, ancestors: FrameSnapshot[]): TargetVerdict {
  if (top.frameId !== 0) return { ok: false, reason: "no_top_frame" };
  const topOrigin = proposeOrigin(top.url);
  if (!topOrigin.ok) return topOrigin;
  if (target.frameId === 0 && target.documentId !== top.documentId) return { ok: false, reason: "navigated" };
  const chain = target.frameId === 0 ? [] : ancestors;
  if (target.frameId !== 0) {
    // Each ancestor must be the frame the previous one names as its parent, starting from the target's own parentFrameId,
    // and the walk must end at the top frame. A missing or substituted link is refused, never skipped.
    let child: FrameSnapshot = target;
    for (const ancestor of chain) {
      if (child.frameId === 0 || ancestor.frameId !== child.parentFrameId) return { ok: false, reason: "no_top_frame" };
      child = ancestor;
    }
    if (child.frameId !== 0 || chain.some((f) => f.tabId !== top.tabId)) return { ok: false, reason: "no_top_frame" };
  }
  for (const frame of [top, target, ...chain]) {
    if (frame.tabId !== top.tabId) return { ok: false, reason: "other_tab" };
    if (frame.errorOccurred) return { ok: false, reason: "no_frame" };
    if (frame.documentLifecycle !== "active") return { ok: false, reason: "frame_not_active" };
    if (!frame.documentId) return { ok: false, reason: "no_document_id" };
    const origin = proposeOrigin(frame.url);
    if (!origin.ok) return origin;
    if (origin.origin !== topOrigin.origin) return { ok: false, reason: "cross_origin_frame" };
  }
  return {
    ok: true,
    target: {
      tabId: target.tabId,
      frameId: target.frameId,
      documentId: target.documentId as string,
      origin: topOrigin.origin,
      topOrigin: topOrigin.origin,
      topDocumentId: top.documentId as string,
    },
  };
}

// The frame-change defence. `before` is what the host was asked about; `after` is the browser's report taken once the
// host answered, immediately before the secret is delivered. Any difference at all cancels the fill. Returns null when
// nothing changed, else the reason.
export function frameChanged(before: FillTarget, after: FillTarget): string | null {
  if (before.tabId !== after.tabId) return "other_tab";
  if (before.frameId !== after.frameId) return "other_frame";
  if (before.topDocumentId !== after.topDocumentId) return "navigated";
  if (before.documentId !== after.documentId) return "navigated";
  if (before.topOrigin !== after.topOrigin || before.origin !== after.origin) return "navigated";
  return null;
}

// The tab and its top frame must agree about where they are: a mismatch is a navigation in flight.
export function tabAgreesWithTop(tab: { url?: string; status?: string }, top: FrameSnapshot): boolean {
  if (tab.status !== undefined && tab.status !== "complete") return false;
  if (tab.url === undefined) return true;
  const tabOrigin = proposeOrigin(tab.url);
  const topOrigin = proposeOrigin(top.url);
  return tabOrigin.ok && topOrigin.ok && tabOrigin.origin === topOrigin.origin;
}

export interface Summary {
  id: string;
  title: string;
  username: string;
}

// Update or new? A captured login proposes an UPDATE only when exactly one offered login for this site has that exact
// user name. Zero or several: it is proposed as a new login, never as a guess at which item to overwrite. The owner
// still confirms the change in the app; nothing is overwritten silently.
export function proposeUpdate(username: string, offered: Summary[]): { id: string; title: string } | null {
  if (username === "") return null;
  const same = offered.filter((item) => item.username === username);
  const only = same[0];
  return same.length === 1 && only ? { id: only.id, title: only.title } : null;
}

export const MAX_PASSWORD_BYTES = 1024;
export const MAX_USERNAME_CHARS = 256;

// The limits the host enforces, applied before anything is stored: a field outside them is not a capture.
export function validCaptureFields(username: unknown, password: unknown): boolean {
  if (typeof username !== "string" || typeof password !== "string") return false;
  if (password === "" || password.includes("\0")) return false;
  if (new TextEncoder().encode(password).length > MAX_PASSWORD_BYTES) return false;
  if (Array.from(username).length > MAX_USERNAME_CHARS) return false;
  for (const ch of username) {
    const code = ch.codePointAt(0) ?? 0;
    if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) return false;
  }
  return true;
}
