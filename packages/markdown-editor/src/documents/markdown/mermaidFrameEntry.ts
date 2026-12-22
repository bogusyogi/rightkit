import { sanitizeMermaidSvg } from "./mermaidSvgSanitize.js";

export interface MermaidTheme {
  key: string;
  dark: boolean;
  background: string;
  panel: string;
  text: string;
  border: string;
  accent: string;
  fontFamily: string;
}

export type FrameRender = (id: string, code: string, theme: MermaidTheme) => Promise<string>;
export type RendererWindow = Window & { renderDocumentMermaid?: FrameRender };

const IMAGE_PLACEHOLDER =
  "data:image/svg+xml," +
  encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"/>');

function installImageDecodeFallback() {
  const image = HTMLImageElement.prototype;
  const decode = image.decode;
  // Mermaid 12.2 image nodes decode their source for layout before emitting an SVG image.
  // Keep their geometry and edges even when the source is unavailable under the frame CSP.
  image.decode = async function (this: HTMLImageElement) {
    if (/^data:/i.test(this.getAttribute("src") ?? "")) {
      try {
        await decode.call(this);
        return;
      } catch {
        // Invalid inline assets use the same fallback as blocked sources.
      }
    }
    this.src = IMAGE_PLACEHOLDER;
    await decode.call(this);
  };
  return () => {
    image.decode = decode;
  };
}

// The host imports this module to locate its Vite output. Only the renderer document
// installs the entry point & imports Mermaid, so its DOM and Image live in that realm.
export const mermaidFrameModuleUrl = import.meta.url;

if (window.location.href === "about:srcdoc" && document.querySelector('meta[name="document-mermaid-frame"]')) {
  const renderer = window as RendererWindow;
  renderer.renderDocumentMermaid = async (id, code, theme) => {
    const { default: mermaid } = await import("mermaid");
    await document.fonts.load(`16px ${theme.fontFamily}`).catch(() => undefined);
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      theme: "base",
      darkMode: theme.dark,
      // Mermaid's math labels require XHTML foreignObject output so its bundled KaTeX can emit
      // MathML. sanitizeMermaidSvg narrows that XHTML before it reaches the reader.
      htmlLabels: true,
      flowchart: { htmlLabels: true, padding: 18, useMaxWidth: false },
      themeVariables: {
        darkMode: theme.dark,
        background: theme.background,
        primaryColor: theme.panel,
        primaryTextColor: theme.text,
        primaryBorderColor: theme.border,
        lineColor: theme.accent,
        secondaryColor: theme.background,
        tertiaryColor: theme.panel,
        textColor: theme.text,
        titleColor: theme.text,
        edgeLabelBackground: theme.background,
        noteBkgColor: theme.panel,
        noteTextColor: theme.text,
        noteBorderColor: theme.border,
        clusterBkg: theme.panel,
        clusterBorder: theme.border,
        fontFamily: theme.fontFamily,
      },
      themeCSS: `.label text, .nodeLabel, .edgeLabel { color: ${theme.text}; fill: ${theme.text}; } .edgePath .path { stroke: ${theme.accent}; }`,
    });
    const restoreImageDecode = installImageDecodeFallback();
    try {
      const { svg } = await mermaid.render(id, code);
      const clean = sanitizeMermaidSvg(svg);
      if (!clean) throw new Error("Mermaid returned an invalid diagram.");
      return clean;
    } finally {
      restoreImageDecode();
      // Mermaid leaves its temporary error SVG mounted after some render failures.
      document.body.replaceChildren();
    }
  };
}
