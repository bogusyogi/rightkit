// Locked-down HTML email renderer (sandboxed iframe + CSP). Extracted from
// App.tsx (M5) so ReaderView can own the reading pane. The CSP + DOMPurify +
// data:-only image policy are the untrusted-content security boundary.
//
// Find-in-page: because the iframe is same-origin (no allow-scripts), the app
// can read its DOM to power find. Each frame registers an IframeFind provider
// (search/paint/clear via the CSS Custom Highlight API — paint-only, no DOM
// mutation) and intercepts Ctrl/Cmd+F inside the iframe to open the app FindBar
// instead of WebView2's native find.
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { EMPTY_IMG_SRC, isSafeDataImageSrc, isLocalCachedImg } from "../lib/imageTrust.js";
import { sanitizeHtml } from "../lib/html.js";
import { getEmailFrameShortcuts } from "../lib/emailFrameShortcuts.js";
import { mailHost, mailLabels, mailReaderDocument, type ReaderDocumentLook } from "../lib/host.js";
import {
  applyHighlights,
  clearHighlights,
  findLiteralMatches,
  getVisibleTextNodes,
  rangesForMatches,
  type IframeFind,
  type SearchOptions,
  type TextMatch,
} from "../lib/searchUtils.js";

/** Sanitize email HTML (strip scripts, handlers, javascript: URLs) and remove
 * any direct remote img source. Remote images only render after Rust fetches
 * and rewrites them to data: URLs; the iframe CSP is the security boundary.
 * Inline data: images are kept. */
function prepareBody(html: string, loadImages: boolean): string {
  const clean = sanitizeHtml(html, { imageScheme: mailHost().imageScheme });
  const doc = new DOMParser().parseFromString(clean, "text/html");
  const quote = doc.querySelector(".gmail_quote, blockquote");
  if (quote && quote.parentElement && !quote.closest("details")) {
    const details = doc.createElement("details");
    const summary = doc.createElement("summary");
    summary.textContent = mailLabels().emailShowQuoted;
    details.appendChild(summary);
    quote.parentElement.insertBefore(details, quote);
    details.appendChild(quote);
  }
  const hideImage = (img: HTMLImageElement, reason: string) => {
    img.setAttribute("src", EMPTY_IMG_SRC);
    img.setAttribute(mailHost().blockedImageAttribute, reason);
  };
  doc.querySelectorAll("img").forEach((img) => {
    const src = (img.getAttribute("src") || "").trim();
    const srcset = img.getAttribute("srcset") || "";
    if (/\bhttps?:|\bdata:image\//i.test(srcset)) img.removeAttribute("srcset");
    if (isLocalCachedImg(src)) {
      // Already fetched + normalized by Rust and served via the host's image protocol
      // (<scheme>:// or, on Windows, http://<scheme>.localhost/).
    } else if (/^https?:/i.test(src)) {
      hideImage(img, loadImages ? "loading" : "blocked");
    } else if (/^data:image\//i.test(src) && !isSafeDataImageSrc(src)) {
      hideImage(img, "unsafe-data");
    }
  });
  doc.querySelectorAll("source").forEach((source) => {
    const srcset = source.getAttribute("srcset") || "";
    if (/\bhttps?:|\bdata:image\//i.test(srcset)) source.removeAttribute("srcset");
  });
  // Every link asks for a new window: the shell refuses the window and opens the address in the
  // system browser. In-place navigation is blocked by the page's CSP, and WebKit runs no listener
  // of ours in a frame without scripts, so nothing else can act on a click.
  // An SVG link may name its address only in xlink:href: it is moved to href and handled alike.
  doc.querySelectorAll("a").forEach((link) => {
    const xlink = link.getAttribute("xlink:href");
    if (xlink === null) return;
    if (!link.hasAttribute("href")) link.setAttribute("href", xlink);
    link.removeAttribute("xlink:href");
  });
  doc.querySelectorAll("a[href], area[href]").forEach((link) => {
    if ((link.getAttribute("href") || "").trim().startsWith("#")) return;
    link.setAttribute("target", "_blank");
    link.setAttribute("rel", "noopener noreferrer");
  });
  return doc.body.innerHTML;
}

/** Wrap an email HTML body in a locked-down document: sandboxed iframe + a CSP
 * that blocks scripts, fetches, forms, and direct remote image loads. */
function buildReaderDoc(body: string, look: ReaderDocumentLook): string {
  const { imageScheme, blockedImageAttribute } = mailHost();
  const csp =
    `default-src 'none'; img-src data: ${imageScheme}: http://${imageScheme}.localhost; style-src 'unsafe-inline'; font-src data:`;
  const activeText = look.highlightActiveText ?? look.background;
  const quoteToggle = look.quoteToggle ?? `color-mix(in srgb, ${look.text} 55%, transparent)`;
  const quoteRule = look.quoteRule ?? `color-mix(in srgb, ${look.text} 20%, transparent)`;
  const reset =
    `html,body{margin:0;padding:0;background:${look.background}}` +
    `body{font:14px/1.5 ${look.fontFamily};color:${look.text};` +
    "word-wrap:break-word;overflow-wrap:break-word}" +
    (look.link ? `a{color:${look.link}}` : "") +
    "img{max-width:100%;height:auto}" +
    `img[${blockedImageAttribute}]{display:none!important}` +
    `summary{cursor:pointer;color:${quoteToggle};font-size:13px;margin:8px 0;list-style:none}` +
    "summary::-webkit-details-marker{display:none}" +
    `details>*:not(summary){border-left:2px solid ${quoteRule};padding-left:10px;margin-top:6px}` +
    // Find-in-page highlights (the iframe is its own document — the app's
    // ::highlight rules don't reach it).
    `::highlight(search-match){background-color:${look.highlight}}` +
    `::highlight(search-match-active){background-color:${look.highlightActive};color:${activeText}}`;
  return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp}"><style>${reset}</style></head><body>${body}</body></html>`;
}

/** HTML email body in a locked-down iframe that grows to fit its content. */
export function EmailFrame({
  html,
  title,
  loadImages,
  findId,
  registerFind,
  className = "msg-html",
  look,
}: {
  html: string;
  title: string;
  loadImages: boolean;
  /** Stable id (message id) for the find registry; omit to disable find here. */
  findId?: string;
  /** Register/unregister this frame's per-iframe search surface. */
  registerFind?: (id: string, api: IframeFind | null) => void;
  /** Class of the iframe element. */
  className?: string;
  /** The email document's look; defaults to the host's `readerDocument`. */
  look?: ReaderDocumentLook;
}) {
  const ref = useRef<HTMLIFrameElement>(null);
  const obs = useRef<ResizeObserver | null>(null);
  const docRef = useRef<Document | null>(null);
  const winRef = useRef<Window | null>(null);
  const matchesRef = useRef<TextMatch[]>([]);

  function fit() {
    const f = ref.current;
    if (!f) return;
    try {
      const doc = f.contentDocument;
      if (!doc) return;
      const h = Math.max(
        doc.documentElement ? doc.documentElement.scrollHeight : 0,
        doc.body ? doc.body.scrollHeight : 0
      );
      if (h > 0 && Math.abs(h - f.clientHeight) > 1) f.style.height = `${h}px`;
    } catch {
      /* contentDocument blocked — leave the CSS height */
    }
  }

  function observe() {
    obs.current?.disconnect();
    try {
      const body = ref.current?.contentDocument?.body;
      if (body && "ResizeObserver" in window) {
        obs.current = new ResizeObserver(() => fit());
        obs.current.observe(body);
      }
    } catch {
      /* ignore */
    }
  }

  // Per-iframe search surface (created once; methods read refs at call time).
  // Resolve the iframe's live document/window, capturing into refs. Falls back
  // to reading the iframe element directly so search works even if the raf watch
  // hasn't captured the doc yet (e.g. a second message that loaded late).
  const liveDoc = () => {
    const f = ref.current;
    const doc = docRef.current || f?.contentDocument || null;
    const win = winRef.current || f?.contentWindow || null;
    if (doc) docRef.current = doc;
    if (win) winRef.current = win;
    return { doc, win };
  };
  const [api] = useState<IframeFind>(() => ({
    el: () => ref.current,
    search: (q: string, opts: SearchOptions) => {
      const { doc, win } = liveDoc();
      if (!doc?.body || !win || !q) {
        matchesRef.current = [];
        if (win) clearHighlights(win);
        return 0;
      }
      const nodes = getVisibleTextNodes(doc.body, win);
      const full = nodes.map((n) => n.node.nodeValue || "").join("");
      matchesRef.current = findLiteralMatches(full, q, opts);
      return matchesRef.current.length;
    },
    paint: (activeLocalIndex: number, scroll = true) => {
      const { doc, win } = liveDoc();
      if (!doc?.body || !win) return;
      const ranges = rangesForMatches(matchesRef.current, doc, win);
      applyHighlights(ranges, activeLocalIndex, win);
      const active = ranges[activeLocalIndex];
      if (active && scroll) active.startContainer.parentElement?.scrollIntoView({ block: "center" });
    },
    clear: () => {
      matchesRef.current = [];
      const { win } = liveDoc();
      if (win) clearHighlights(win);
    },
  }));

  // Register this frame's search surface for the thread-wide coordinator.
  useEffect(() => {
    if (!registerFind || !findId) return;
    registerFind(findId, api);
    return () => registerFind(findId, null);
  }, [registerFind, findId, api]);

  // Size on load + a few post-load ticks (fonts/tables/images settle).
  // Each tick disconnects the old observer before re-attaching to the current
  // body, so a srcDoc change doesn't silently strand the observer on the old
  // document.
  useEffect(() => {
    obs.current?.disconnect();
    obs.current = null;
    const tick = () => {
      fit();
      obs.current?.disconnect();
      try {
        const body = ref.current?.contentDocument?.body;
        if (body && "ResizeObserver" in window) {
          obs.current = new ResizeObserver(() => fit());
          obs.current.observe(body);
        }
      } catch { /* cross-origin guard */ }
    };
    const timers = [0, 80, 300, 800, 1500].map((d) => window.setTimeout(tick, d));
    return () => {
      timers.forEach(window.clearTimeout);
      obs.current?.disconnect();
      obs.current = null;
    };
  }, [html, loadImages]);

  // Capture the iframe's document/window once srcDoc loads and attach the
  // Find-only shortcut registry to the iframe document (same-origin + focusable →
  // keystrokes fire in the iframe doc, not the parent), so Ctrl/Cmd+F opens the
  // app FindBar instead of WebView2's native find. No other shortcut is attached
  // to email content. Uses a real load listener + an "already loaded" check because
  // for srcDoc iframes React's onLoad reliably misses the first-mount load.
  useLayoutEffect(() => {
    const iframe = ref.current;
    if (!iframe) return;
    let attachedDoc: Document | null = null;
    let detachKeys: (() => void) | null = null;
    let raf = 0;
    let attempts = 0;
    const detach = () => {
      detachKeys?.();
      detachKeys = null;
      attachedDoc = null;
    };
    const setup = () => {
      const doc = iframe.contentDocument;
      const win = iframe.contentWindow;
      if (!doc) return;
      docRef.current = doc;
      winRef.current = win;
      if (attachedDoc !== doc) {
        detach();
        detachKeys = getEmailFrameShortcuts().attach(doc);
        attachedDoc = doc;
      }
    };
    const watch = () => {
      setup();
      attempts += 1;
      if (attempts < 120) raf = window.requestAnimationFrame(watch);
    };
    // A frame registers before its document has loaded: register again once it has, so an open
    // find searches the text that is really there.
    const loaded = () => {
      setup();
      if (registerFind && findId) registerFind(findId, api);
    };
    iframe.addEventListener("load", loaded);
    setup();
    raf = window.requestAnimationFrame(watch);
    return () => {
      if (raf) window.cancelAnimationFrame(raf);
      iframe.removeEventListener("load", loaded);
      detach();
    };
  }, [html, loadImages, registerFind, findId, api]);

  // Sanitising parses the whole message, so it runs only when the body or the image permission
  // changes. The look is applied on every render, so a theme change still reaches the frame.
  const body = useMemo(() => prepareBody(html, loadImages), [html, loadImages]);

  return (
    <iframe
      ref={ref}
      className={className}
      // allow-popups: a clicked link reaches the shell, which opens no window (see prepareBody).
      sandbox="allow-same-origin allow-popups"
      srcDoc={buildReaderDoc(body, look ?? mailReaderDocument())}
      title={title}
      onLoad={() => {
        fit();
        observe();
      }}
    />
  );
}
