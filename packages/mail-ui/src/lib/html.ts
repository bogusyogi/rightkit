// DOM-dependent HTML helpers (need a browser DOMParser; not unit-testable in
// plain node, unlike lib/mail.ts).
import DOMPurify from "dompurify";

// DOMPurify already strips <script> and event handlers. FORBID_TAGS adds
// defense-in-depth for elements that have no place in a rendered email and that
// flow into the compose seed (useThreadView seedHtml): interactive form
// controls, plugin embeds, and <base>/<link> which can hijack URL resolution or
// pull external CSS. <style> is intentionally NOT forbidden — emails rely on it.
const SANITIZE_CONFIG = {
  ADD_ATTR: ["target", "rel"],
  FORBID_TAGS: ["form", "input", "button", "select", "textarea", "object", "embed", "base", "link"],
};

/** `imageScheme` additionally keeps `<img src>` values of that one scheme (the host's cached-image
 *  protocol, which DOMPurify's URI rule would otherwise drop). Only the email reader passes it. */
export function sanitizeHtml(html: string, { imageScheme }: { imageScheme?: string } = {}): string {
  const clean = purify(html, imageScheme);
  try {
    const doc = new DOMParser().parseFromString(clean, "text/html");
    doc.querySelectorAll<HTMLAnchorElement>("a[target]").forEach((a) => {
      const target = (a.getAttribute("target") || "").toLowerCase();
      if (!target || target === "_self") return;
      const rel = new Set(
        (a.getAttribute("rel") || "")
          .split(/\s+/)
          .map((x) => x.trim().toLowerCase())
          .filter(Boolean)
      );
      rel.add("noopener");
      rel.add("noreferrer");
      a.setAttribute("rel", [...rel].join(" "));
    });
    return doc.body.innerHTML;
  } catch {
    return clean.replace(/\starget\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/gi, "");
  }
}

function purify(html: string, imageScheme: string | undefined): string {
  if (!imageScheme) return DOMPurify.sanitize(html, SANITIZE_CONFIG);
  const prefix = `${imageScheme.toLowerCase()}:`;
  const keep = (node: Element, data: { attrName: string; attrValue: string; forceKeepAttr?: boolean }) => {
    if (node.nodeName === "IMG" && data.attrName === "src" && data.attrValue.toLowerCase().startsWith(prefix)) {
      data.forceKeepAttr = true;
    }
  };
  // Hooks are global to the DOMPurify instance, so this one is removed again at once.
  DOMPurify.addHook("uponSanitizeAttribute", keep);
  try {
    return DOMPurify.sanitize(html, SANITIZE_CONFIG);
  } finally {
    DOMPurify.removeHook("uponSanitizeAttribute", keep);
  }
}

/** Split inline formatting at line breaks: `<b>a<br>b</b>` becomes `<b>a</b><br><b>b</b>`. */
function liftBreaks(node: ChildNode): ChildNode[] {
  if (!(node instanceof Element) || !node.querySelector("br")) return [node];
  const out: ChildNode[] = [];
  let run: ChildNode[] = [];
  const close = () => {
    if (!run.length) return;
    const part = node.cloneNode(false) as Element;
    part.append(...run);
    out.push(part);
    run = [];
  };
  for (const child of Array.from(node.childNodes).flatMap(liftBreaks)) {
    if (child.nodeName === "BR") {
      close();
      out.push(child);
    } else {
      run.push(child);
    }
  }
  close();
  return out;
}

type SignatureRow = { element: Element; nodes: ChildNode[]; text: string };

const HTML_SIGNATURE = /<\/?(a|b|br|div|em|font|h[1-6]|i|img|li|ol|p|span|strong|table|td|tr|u|ul)(\s[^<>]*)?\/?>/i;
const BLOCK_TAGS = new Set(["P", "DIV", "TABLE", "TBODY", "THEAD", "TR", "UL", "OL", "LI", "CENTER", "BLOCKQUOTE", "H1", "H2", "H3", "H4", "H5", "H6"]);

/** A signature written as HTML; anything else is plain text, shown as typed. */
export function isHtmlSignature(signature: string): boolean {
  return HTML_SIGNATURE.test(signature);
}

/** Block elements become their content on lines of its own, so that a signature is one paragraph
 *  of `<br>`-separated lines, the shape `replaceSignatureBlock` finds again. */
function flattenBlocks(node: Node, out: Node[]): void {
  const lineBreak = () => {
    if (out.length && out[out.length - 1].nodeName !== "BR") out.push(node.ownerDocument!.createElement("br"));
  };
  for (const child of Array.from(node.childNodes)) {
    if (child.nodeName === "STYLE") continue;
    // Indentation of the HTML source is not text.
    if (child.nodeType === 3 && /\n/.test(child.textContent ?? "") && !child.textContent?.trim()) continue;
    if (BLOCK_TAGS.has(child.nodeName)) {
      lineBreak();
      flattenBlocks(child, out);
      lineBreak();
    } else {
      out.push(child);
    }
  }
}

/** A signature as inline HTML: sanitized when written as HTML, escaped when plain. */
export function signatureHtml(signature: string): string {
  if (!isHtmlSignature(signature)) return plainToHtml(signature);
  const doc = new DOMParser().parseFromString(sanitizeHtml(signature), "text/html");
  const nodes: Node[] = [];
  flattenBlocks(doc.body, nodes);
  while (nodes[nodes.length - 1]?.nodeName === "BR") nodes.pop();
  const box = doc.createElement("div");
  box.append(...nodes);
  return box.innerHTML;
}

/** The text of each line of a signature, as the compose body shows it. */
function signatureLines(signature: string): string[] {
  if (!isHtmlSignature(signature)) return signature.replace(/\s+$/, "").split(/\r?\n/);
  const doc = new DOMParser().parseFromString(signatureHtml(signature), "text/html");
  const lines = [""];
  for (const node of Array.from(doc.body.childNodes).flatMap(liftBreaks)) {
    if (node.nodeName === "BR") lines.push("");
    else lines[lines.length - 1] += node.textContent ?? "";
  }
  return lines;
}

/**
 * Swap the signature block of a compose body: a "--" line followed by exactly the lines of
 * `oldSignature`. A plain-text signature goes in as text, an HTML one sanitized (`signatureHtml`).
 * An empty `newSignature` removes the block. An empty `oldSignature` means there is none yet, and the
 * new one is inserted above the forwarded-message marker or the quote header, else at the end.
 * Returns null when there is nothing to do, a hand-edited block is there, or the old block cannot be
 * identified, and the caller must then leave the body as it is. Nothing at or after a
 * forwarded-message marker is changed, so a signature inside forwarded mail is never touched.
 * `quoteHeader` writes the line that introduces a quoted reply.
 */
export function replaceSignatureBlock(
  html: string,
  oldSignature: string,
  newSignature: string,
  forwardMarkers: string[] = [],
  quoteHeader?: (when: string, who: string) => string,
): string | null {
  const normal = (s: string) => s.replace(/\s+/g, " ").trim();
  const markers = forwardMarkers.map(normal).filter(Boolean);
  const header = quoteHeader
    ? new RegExp(
        `^${normal(quoteHeader("\u0001", "\u0001"))
          .split("\u0001")
          .map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
          .join(".*")}$`,
      )
    : null;
  const doc = new DOMParser().parseFromString(html, "text/html");

  // The body as lines: one per <br>-separated row of a paragraph, one for any other element.
  const rows: SignatureRow[] = [];
  for (const element of Array.from(doc.body.children)) {
    if (element.nodeName !== "P") {
      rows.push({ element, nodes: [], text: normal(element.textContent ?? "") });
      continue;
    }
    // Formatting applied across lines puts their breaks inside one inline element.
    element.replaceChildren(...Array.from(element.childNodes).flatMap(liftBreaks));
    const split: ChildNode[][] = [[]];
    for (const node of Array.from(element.childNodes)) {
      if (node.nodeName === "BR") split.push([]);
      else split[split.length - 1].push(node);
    }
    for (const nodes of split) {
      rows.push({ element, nodes, text: normal(nodes.map((n) => n.textContent ?? "").join("")) });
    }
  }

  // A quoted marker starts with ">".
  const forwarded = rows.findIndex((row) => !row.text.startsWith(">") && markers.some((m) => row.text.includes(m)));
  const quoted = header
    ? rows.findIndex((row, i) => header.test(row.text) && !!rows.slice(i + 1).find((r) => r.text)?.text.startsWith(">"))
    : -1;
  const found = [forwarded, quoted].filter((i) => i >= 0);
  const boundary = found.length ? Math.min(...found) : -1;

  const signatureBlock = () => {
    const block = doc.createDocumentFragment();
    block.append("-- ", doc.createElement("br"));
    const template = doc.createElement("template");
    template.innerHTML = signatureHtml(newSignature);
    block.append(template.content);
    return block;
  };

  if (!normal(oldSignature)) {
    if (!normal(newSignature)) return null;
    // A block that was edited by hand stays as written, and a second one is not added.
    if (rows.slice(0, boundary < 0 ? rows.length : boundary).some((row) => row.text === "--")) return null;
    const at = rows[boundary];
    if (at?.nodes.length) {
      const block = signatureBlock();
      block.append(doc.createElement("br"), doc.createElement("br"));
      at.element.insertBefore(block, at.nodes[0]);
    } else {
      const paragraph = doc.createElement("p");
      paragraph.append(signatureBlock());
      doc.body.insertBefore(paragraph, at?.element ?? null);
    }
    return doc.body.innerHTML;
  }

  const wanted = ["--", ...signatureLines(oldSignature).map(normal)];
  const limit = forwarded >= 0 ? forwarded : rows.length;
  for (let start = 0; start + wanted.length <= limit; start++) {
    const { element } = rows[start];
    if (!wanted.every((line, k) => rows[start + k].element === element && rows[start + k].text === line)) continue;
    const first = rows[start].nodes[0];
    const lastRow = rows[start + wanted.length - 1].nodes;
    const last = lastRow[lastRow.length - 1];
    if (!first || !last) return null;
    const after = last.nextSibling;
    const before = first.previousSibling;
    let node: ChildNode | null = first;
    while (node && node !== after) {
      const next: ChildNode | null = node.nextSibling;
      node.remove();
      node = next;
    }
    if (normal(newSignature)) {
      element.insertBefore(signatureBlock(), after);
    } else {
      // The blank row an insertion left above the boundary goes with the block, so that switching
      // identities back and forth does not pile up empty lines.
      const gap = start + wanted.length;
      if (after?.nodeName === "BR") {
        if (boundary === gap + 1 && rows[gap].element === element && !rows[gap].nodes.length) {
          after.nextSibling?.remove();
        }
        after.remove();
      } else if (before?.nodeName === "BR") {
        before.remove();
      }
      if (!element.childNodes.length) element.remove();
    }
    return doc.body.innerHTML;
  }
  return null;
}

/** Escape + newline→<br> so a plain seed (signature, quoted reply) lands as
 *  valid HTML inside the contentEditable compose body. */
export function plainToHtml(s: string): string {
  const esc = s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  return esc.replace(/\r?\n/g, "<br>");
}

/** A `cid:` value is untrusted: a malformed percent escape is kept as written, never thrown. */
function decodeCid(cid: string): string {
  try {
    return decodeURIComponent(cid);
  } catch {
    return cid;
  }
}

/** Rewrite `src="cid:…"` inline-image refs to their resolved data URL (when the
 *  cid→url map has an entry). */
export function rewriteCids(html: string, map?: Record<string, string>): string {
  if (!map) return html;
  return html.replace(/src\s*=\s*(["']?)cid:([^"'\s>]+)\1/gi, (whole, _q, cid) => {
    const url = map[cid] || map[decodeCid(cid)];
    return url ? `src="${url}"` : whole;
  });
}

/** Rewrite remote http(s) image srcs to their cached data URL (when fetched). */
export function rewriteRemoteImgs(html: string, map?: Record<string, string>): string {
  if (!map || Object.keys(map).length === 0) return html;
  return html.replace(
    /(<img\b[^>]*?\bsrc\s*=\s*)(["']?)(https?:\/\/[^"'\s>]+)\2/gi,
    (whole, pre, _q, url) => {
      const data = map[url];
      return data ? `${pre}"${data}"` : whole;
    }
  );
}

/** Flatten an HTML email body to plain text for previews/quotes, dropping
 *  non-visible nodes whose text would otherwise leak (CSS rules, VML, scripts). */
export function htmlToText(html: string): string {
  try {
    const doc = new DOMParser().parseFromString(html, "text/html");
    doc.querySelectorAll("style, script, head, title, noscript").forEach((el) => el.remove());
    return (doc.body.textContent || "").replace(/\s+/g, " ").trim();
  } catch {
    return html
      .replace(/<style[\s\S]*?<\/style>/gi, " ")
      .replace(/<script[\s\S]*?<\/script>/gi, " ")
      .replace(/<[^>]+>/g, " ")
      .replace(/\s+/g, " ")
      .trim();
  }
}
