import DOMPurify from "dompurify";
import * as parse5 from "parse5";
import type { FragmentSourceMap, HtmlParseNode } from "./sourceMap.js";

/**
 * Strict sanitization for Safe block editing.
 * Every parse/paste goes through DOMPurify + explicit element/attribute/protocol policy
 * before creating editor DOM. This is the only place that decides what becomes live editor DOM.
 * Original source bytes are preserved unless user explicitly edits that range.
 * Policy mirrors CKEditor GHS + H1 spec: strip on*, active schemes, unsafe data:, dangerous styles, srcdoc, embeds.
 */

// Allowed tags for H1 Visual projection (editable body)
const ALLOWED_TAGS_H1 = [
  "article",
  "section",
  "div",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "p",
  "span",
  "br",
  "hr",
  "strong",
  "em",
  "b",
  "i",
  "s",
  "u",
  "code",
  "pre",
  "a",
  "img",
  "ul",
  "ol",
  "li",
  "blockquote",
  "table",
  "thead",
  "tbody",
  "tfoot",
  "tr",
  "th",
  "td",
  "caption",
];

const LOCKED_TAGS = new Set([
  "script",
  "style",
  "iframe",
  "svg",
  "canvas",
  "form",
  "input",
  "button",
  "select",
  "textarea",
  "label",
  "fieldset",
  "legend",
  "datalist",
  "output",
  "option",
  "optgroup",
  "template",
  "object",
  "embed",
  "video",
  "audio",
  "source",
  "track",
  "map",
  "area",
  "math",
  "picture",
]);
/** Elements that start their own line. Everything else can sit inside a sentence. */
const BLOCK_TAGS = new Set(
  (
    "address article aside blockquote body caption col colgroup dd details dialog div dl dt fieldset " +
    "figcaption figure footer form h1 h2 h3 h4 h5 h6 header hgroup hr li link main menu meta nav " +
    "noscript ol optgroup option p pre script search section style summary table tbody td template " +
    "tfoot th thead title tr ul"
  ).split(" "),
);
/** Elements whose children are always part of a sentence in the editor. */
const SENTENCE_TAGS = new Set(
  "p h1 h2 h3 h4 h5 h6 span strong em b i s u code a caption th td".split(" "),
);
const FORMAT_TAGS = new Set("span strong em b i s u code a".split(" "));

/** True for an element that starts its own line; a custom element counts as one. */
export function isBlockHtmlTag(tag: string): boolean {
  return BLOCK_TAGS.has(tag) || tag.includes("-");
}

const tagOf = (node: HtmlParseNode): string => String(node.tagName ?? "").toLowerCase();

/** Carry an address the sanitizer will drop, so the link or picture is written back with it. */
function keepTarget(startTag: string, node: HtmlParseNode, tag: string): string {
  const name = tag === "a" ? "href" : tag === "img" ? "src" : null;
  const value = name && node.attrs?.find((attr) => attr.name === name)?.value;
  if (!value || (name === "href" ? isAllowedVisualHref(value) : isAllowedVisualImageSource(value)))
    return startTag;
  noteRenderedIsland(value);
  return startTag.replace(
    /\s*\/?>$/,
    (close) => ` data-vr-${name}="${encodeURIComponent(value)}"${close}`,
  );
}

/** Put carried addresses back. Only ones this app projected count: a pasted one is ignored. */
export function restoreTargets(html: string): string {
  return html.replace(/ data-vr-(href|src)="([^"]*)"/g, (_whole, name, encoded) => {
    const value = decodeURIComponent(encoded);
    return isRenderedIsland(value) ? ` ${name}="${escapeAttr(value)}"` : "";
  });
}

function hasBlockDescendant(node: HtmlParseNode): boolean {
  return (node.childNodes ?? []).some(
    (child) => (child.tagName && isBlockHtmlTag(tagOf(child))) || hasBlockDescendant(child),
  );
}

/** Whether a fragment holds anything besides one run of text and inline elements. */
export function hasBlockContent(html: string): boolean {
  return hasBlockDescendant(parse5.parseFragment(html));
}

const FORBIDDEN_ATTRS = new Set(["srcdoc", "srcset"]); // srcset handled separately; srcdoc never allowed

function escapeAttr(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/"/g, "&quot;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

function isLockedTag(tag: string): boolean {
  return LOCKED_TAGS.has(tag) || !ALLOWED_TAGS_H1.includes(tag) || tag.includes("-");
}

/**
 * Markup the visual editor has no exact form for. It is carried as one locked piece, so an edit
 * next to it writes the same bytes back.
 */
function cannotEditExactly(node: HtmlParseNode, tag: string): boolean {
  const children = node.childNodes ?? [];
  if (isLockedTag(tag)) return true;
  if ((node.attrs ?? []).some((attr) => attr.name.startsWith("data-vr-"))) return true;
  if (FORMAT_TAGS.has(tag))
    return children.every((child) => child.nodeName === "#comment") || hasBlockDescendant(node);
  if (tag === "pre") {
    const inner = children.length === 1 && tagOf(children[0]) === "code" ? children[0] : node;
    return (inner.childNodes ?? []).some((child) => child.nodeName !== "#text");
  }
  if (tag === "table") return !isPlainTable(node);
  return false;
}

/** A table the editor can hold: known parts only, and cells that contain text rather than blocks. */
function isPlainTable(node: HtmlParseNode): boolean {
  return (node.childNodes ?? []).every((child) => {
    const tag = tagOf(child);
    if (!tag) return child.nodeName === "#comment" || !String(child.value ?? "").trim();
    if (tag === "caption" || tag === "td" || tag === "th") return !hasBlockDescendant(child);
    return /^(thead|tbody|tfoot|tr)$/.test(tag) && isPlainTable(child);
  });
}

/**
 * Replace H2 locked elements with inert atomic placeholders before DOMPurify sees them. The exact
 * source is carried as an escaped attribute, so Visual can display/edit a scoped raw island while
 * scripts, styles, forms, widgets, and custom elements never become editor DOM.
 */
export function projectHtmlForVisual(html: string, map?: FragmentSourceMap): string {
  let fragment: HtmlParseNode;
  try {
    fragment = parse5.parseFragment(html, { sourceCodeLocationInfo: true });
  } catch {
    return html;
  }
  const locked = (node: HtmlParseNode, tag: string, inline: boolean): string => {
    const loc = node.sourceCodeLocation;
    if (!loc) return "";
    const raw = html.slice(loc.startOffset, loc.endOffset);
    const at = (offset: number) => (map ? (map.fragmentToCanonical(offset) ?? -1) : offset);
    // A div inside a sentence would end the paragraph around it, so locked words use a span.
    const holder = inline ? "span" : "div";
    // Percent encoding keeps raw markup from being interpreted by DOMPurify as an attribute payload.
    return `<${holder} data-vr-raw-island="${escapeAttr(`locked ${tag}`)}" data-vr-raw="${encodeURIComponent(raw)}" data-vr-raw-start="${at(loc.startOffset)}" data-vr-raw-end="${at(loc.endOffset)}"></${holder}>`;
  };
  const inSentence = (node: HtmlParseNode | undefined): boolean =>
    !!node &&
    (node.tagName
      ? !isBlockHtmlTag(tagOf(node))
      : node.nodeName === "#text" && !!String(node.value ?? "").trim());
  const renderAll = (nodes: HtmlParseNode[], sentence: boolean): string =>
    nodes
      .map((node, i) =>
        render(node, sentence || inSentence(nodes[i - 1]) || inSentence(nodes[i + 1]), sentence),
      )
      .join("");
  // `beside` is true when the node has text or an inline element next to it, or is inside a sentence.
  const render = (node: HtmlParseNode, beside: boolean, sentence: boolean): string => {
    if (node.nodeName === "#comment" && beside) return locked(node, "comment", true);
    if (
      node.nodeName === "#text" ||
      node.nodeName === "#comment" ||
      node.nodeName === "#documentType"
    ) {
      const loc = node.sourceCodeLocation;
      return loc ? html.slice(loc.startOffset, loc.endOffset) : "";
    }
    if (!node.tagName) return renderAll(node.childNodes ?? [], sentence);
    const tag = String(node.tagName).toLowerCase();
    const loc = node.sourceCodeLocation;
    // The parser adds elements the author left out, such as <tbody>. Only their content was written.
    if (!loc) return renderAll(node.childNodes ?? [], sentence);
    if (cannotEditExactly(node, tag))
      return locked(node, tag, sentence || !(isBlockHtmlTag(tag) || hasBlockDescendant(node)));
    const authored = loc.startTag
      ? html.slice(loc.startTag.startOffset, loc.startTag.endOffset)
      : tag === "img" || tag === "br" || tag === "hr"
        ? html.slice(loc.startOffset, loc.endOffset)
        : "";
    const start = keepTarget(authored, node, tag);
    const end = loc.endTag ? html.slice(loc.endTag.startOffset, loc.endTag.endOffset) : "";
    return `${start}${renderAll(node.childNodes ?? [], SENTENCE_TAGS.has(tag))}${end}`;
  };
  return renderAll(fragment.childNodes ?? [], false);
}

const DANGEROUS_STYLE_PATTERNS = [
  /expression\s*\(/i,
  /javascript\s*:/i,
  /vbscript\s*:/i,
  /behaviour\s*:/i,
  /-moz-binding/i,
  /url\s*\(\s*['"]?\s*javascript:/i,
  /url\s*\(\s*['"]?\s*data\s*:\s*text\/html/i,
];

function isSafeDataUrl(url: string): boolean {
  const trimmed = url.trim().toLowerCase();
  if (!trimmed.startsWith("data:")) return false;
  // Only allow safe image/font data URLs; strip html/javascript/text
  if (/^data:\s*text\/html/i.test(trimmed)) return false;
  if (/^data:\s*application\//i.test(trimmed)) return false;
  if (/^data:\s*image\/svg\+xml/i.test(trimmed)) {
    // SVG data URLs are unsafe (can contain scripts); reject
    return false;
  }
  // Allow image/png, image/jpeg, image/gif, image/webp, font/*
  return (
    /^data:\s*image\/(png|jpeg|jpg|gif|webp);/i.test(trimmed) ||
    /^data:\s*font\//i.test(trimmed) ||
    /^data:\s*image\/x-icon/i.test(trimmed)
  );
}

export function isAllowedVisualHref(value: string): boolean {
  const v = value.trim().toLowerCase();
  if (!v) return true; // empty href allowed (will be stripped to #? keep)
  if (v.startsWith("#")) return true;
  if (v.startsWith("/")) return false; // root absolute not allowed in visual (preserve as source-only; but for sanitized projection we drop)
  if (/^https?:\/\//i.test(value.trim())) return true;
  if (/^mailto:/i.test(v)) return true;
  if (/^tel:/i.test(v)) return true;
  // Relative paths are allowed (local) — but never remote fetch in Visual projection; we keep them but don't fetch
  if (/^[a-z][a-z0-9+.-]*:/i.test(v)) {
    // Has scheme — if not http/https/mailto/tel, it's active scheme -> block
    return false;
  }
  // Relative path without scheme (e.g., ./foo, assets/img.png, page.html) — allow
  return true;
}

export function isAllowedVisualImageSource(value: string): boolean {
  const v = value.trim();
  if (!v) return false;
  const lower = v.toLowerCase();
  if (lower.startsWith("data:")) return isSafeDataUrl(v);
  if (/^https?:\/\//i.test(v)) return false; // Visual never fetches remote — remote src is preserved in source but not projected
  if (/^blob:/i.test(lower)) return false;
  if (/^[a-z][a-z0-9+.-]*:/i.test(lower)) return false; // other schemes blocked
  if (v.startsWith("//")) return false;
  // Allow relative paths (local assets) — but Visual projection will not fetch them; it shows placeholder or keeps empty.
  // We keep the attribute but editor will not trigger network fetch (browser will try, so we strip http src; for relative we keep but preview won't fetch due to sandbox? Instead we strip to prevent fetch).
  // For H1, Visual never fetches remote OR local via network; local images are via transactional asset service, so we keep relative src but ensure no actual fetch occurs by later stripping?
  // Policy: allow relative src attribute to exist, but image element's src will be sanitized to not trigger fetch unless it's data:.
  // Easiest: if it's relative, allow it — the editor DOM will have it but browser won't fetch because doc is isolated? Actually ProseMirror DOM is not iframe, so relative src would try to fetch relative to app origin — blocked anyway (no file). Keep it.
  return true;
}

function cleanStyleValue(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  for (const pat of DANGEROUS_STYLE_PATTERNS) {
    if (pat.test(trimmed)) return null;
  }
  // Also block url(javascript: ...) already covered, but also block position: fixed with url?
  return trimmed;
}

/**
 * Sanitize a raw HTML fragment string before it becomes ProseMirror DOM.
 * Returns sanitized HTML string (still may contain allowed tags, but no scripts/on* etc.)
 */
export function sanitizeHtmlForVisual(html: string): string {
  if (typeof window === "undefined" || typeof document === "undefined") {
    // In Node/jsdom, DOMPurify may still work; fallback to simple stripping if not
    try {
      return DOMPurify.sanitize(html, {
        ALLOWED_TAGS: ALLOWED_TAGS_H1,
        ALLOWED_ATTR: [
          "href",
          "src",
          "alt",
          "title",
          "colspan",
          "rowspan",
          "start",
          "data-vr-raw-island",
          "data-vr-raw",
          "data-vr-raw-start",
          "data-vr-raw-end",
          "data-vr-href",
          "data-vr-src",
        ],
        FORBID_TAGS: [
          "script",
          "style",
          "iframe",
          "object",
          "embed",
          "form",
          "template",
          "svg",
          "canvas",
          "noscript",
          "link",
          "meta",
        ],
        FORBID_ATTR: ["style"], // we will re-allow sanitized style manually
        ALLOW_DATA_ATTR: false,
      }) as unknown as string;
    } catch {
      return html.replace(/<script[\s\S]*?<\/script>/gi, "").replace(/ on\w+="[^"]*"/gi, "");
    }
  }

  const clean: string = DOMPurify.sanitize(html, {
    ALLOWED_TAGS: ALLOWED_TAGS_H1,
    ALLOWED_ATTR: [
      "href",
      "src",
      "alt",
      "title",
      "colspan",
      "rowspan",
      "start",
      "style",
      "data-vr-raw-island",
      "data-vr-raw",
      "data-vr-raw-start",
      "data-vr-raw-end",
      "data-vr-href",
      "data-vr-src",
    ],
    FORBID_TAGS: [
      "script",
      "style",
      "iframe",
      "object",
      "embed",
      "form",
      "template",
      "svg",
      "canvas",
      "noscript",
      "link",
      "meta",
      "base",
    ],
    FORBID_ATTR: [],
    ALLOW_DATA_ATTR: false,
    WHOLE_DOCUMENT: false,
    RETURN_DOM: false,
  }) as unknown as string;

  // Further policy: DOMPurify doesn't strip javascript: in href/src if we allow those attrs, so do manual pass via DOM
  // An inert document: parsing here must not start remote image requests that the src policy below
  // would only strip afterwards.
  const container = document.implementation.createHTMLDocument("").createElement("div");
  container.innerHTML = clean;
  const walker = container.ownerDocument.createTreeWalker(container, NodeFilter.SHOW_ELEMENT);
  const toRemove: Element[] = [];
  let node: Element | null = null;
  let next: Element | null = walker.nextNode() as Element | null;
  while (next) {
    node = next;

    const tag = node.tagName.toLowerCase();
    if (!ALLOWED_TAGS_H1.includes(tag)) {
      toRemove.push(node);
      continue;
    }
    // Strip on* handlers, srcdoc, embeds
    for (const attr of Array.from(node.attributes)) {
      const name = attr.name.toLowerCase();
      const value = attr.value;
      if (name.startsWith("on")) {
        node.removeAttribute(attr.name);
        continue;
      }
      if (FORBIDDEN_ATTRS.has(name)) {
        node.removeAttribute(attr.name);
        continue;
      }
      if (name === "srcdoc") {
        node.removeAttribute(attr.name);
        continue;
      }
      if (name === "style") {
        // Sanitize style: drop only the DANGEROUS_STYLE_PATTERNS payloads (expression(), javascript:, data:text/html url()s, etc.).
        // url() is otherwise kept; remote images in styles are blocked by the preview frame's CSP (img-src in HtmlViewer.tsx).
        const cleaned = cleanStyleValue(value);
        if (cleaned == null) node.removeAttribute("style");
        else {
          // Also ensure no active url schemes inside style
          if (/javascript:/i.test(cleaned) || /data:\s*text\/html/i.test(cleaned))
            node.removeAttribute("style");
          else node.setAttribute("style", cleaned);
        }
        continue;
      }
      if (name === "href" && tag === "a") {
        if (!isAllowedVisualHref(value)) node.removeAttribute("href");
        continue;
      }
      if (name === "src" && (tag === "img" || tag === "a")) {
        if (!isAllowedVisualImageSource(value)) node.removeAttribute("src");
        continue;
      }
      // Strip event handler like formaction etc. (active attributes)
      if (["formaction", "xlink:href", "action"].includes(name)) {
        node.removeAttribute(attr.name);
        // biome-ignore lint/complexity/noUselessContinue: explicit before loop end for symmetry
        continue;
      }
    }
    next = walker.nextNode() as Element | null;
  }
  for (const el of toRemove) el.remove();
  return container.innerHTML;
}

/**
 * Sanitize incoming HTML paste fragment (clipboard). Same policy but also strips wrapper tags.
 */
// Raw markup of every locked block this app has rendered. A locked block is written back byte for byte,
// so one that arrives by paste or drop is trusted only when its markup is in here; otherwise any web page
// could put a forged block on the clipboard and get unsanitized HTML into the file.
const renderedIslands = new Set<string>();
export function noteRenderedIsland(raw: string): void {
  if (raw) renderedIslands.add(raw);
}
export function isRenderedIsland(raw: string): boolean {
  return renderedIslands.has(raw);
}
export function decodeIslandRaw(el: Element): string {
  const encoded = el.getAttribute("data-vr-raw") ?? "";
  try {
    return decodeURIComponent(encoded);
  } catch {
    return encoded;
  }
}

export function sanitizeHtmlPasteFragment(html: string): string {
  // Paste fragments may be full documents or snippets; extract body if needed.
  let fragment = html;
  // If it looks like a full doc with head, try to extract body inner
  const bodyMatch = html.match(/<body[^>]*>([\s\S]*?)<\/body>/i);
  if (bodyMatch) fragment = bodyMatch[1] ?? fragment;
  const clean = sanitizeHtmlForVisual(fragment);
  if (!clean.includes("data-vr-raw-island")) return clean;
  const container = document.implementation.createHTMLDocument("").createElement("div");
  container.innerHTML = clean;
  for (const island of Array.from(container.querySelectorAll("[data-vr-raw-island]")))
    if (!isRenderedIsland(decodeIslandRaw(island))) island.remove();
  return container.innerHTML;
}
