import type { FrameRender, MermaidTheme, RendererWindow } from "./mermaidFrameEntry.js";

// Keep app scripts, fonts and inline images available for layout. Images in both temporary
// DOM nodes and the renderer realm's Image() are restricted to data URLs.
const FRAME_DOCUMENT = `<!doctype html>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self'; script-src-attr 'none'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src data:; connect-src 'none'; frame-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'">
<meta name="document-mermaid-frame">
<body></body>`;
const RENDER_TIMEOUT_MS = 30_000;

interface RendererFrame {
  iframe: HTMLIFrameElement;
  controller: AbortController;
  ready: Promise<FrameRender>;
}

let frame: RendererFrame | undefined;
let owners = 0;
let counter = 0;
let renderQueue: Promise<void> = Promise.resolve();

function disposeFrame(renderer: RendererFrame) {
  if (frame === renderer) frame = undefined;
  renderer.controller.abort();
  renderer.iframe.remove();
}

export function acquireMermaidRenderer() {
  owners++;
  return () => {
    owners--;
    if (owners === 0 && frame) disposeFrame(frame);
  };
}

function copyReaderFonts(target: Document) {
  const styles = target.createElement("style");
  for (const sheet of document.styleSheets) {
    let rules: CSSRuleList;
    try {
      rules = sheet.cssRules;
    } catch {
      continue;
    }
    for (const rule of rules) {
      if (rule instanceof CSSFontFaceRule) styles.append(rule.cssText);
    }
  }
  target.head.append(styles);
}

function createFrame(): RendererFrame {
  const iframe = document.createElement("iframe");
  // The bundled module loader needs app-origin access. The frame CSP is the resource boundary.
  iframe.setAttribute("sandbox", "allow-scripts allow-same-origin");
  iframe.setAttribute("aria-hidden", "true");
  iframe.tabIndex = -1;
  iframe.style.cssText =
    "position:fixed;inset:0;width:100vw;height:100vh;visibility:hidden;pointer-events:none;border:0";
  iframe.srcdoc = FRAME_DOCUMENT;

  const controller = new AbortController();
  const ready = new Promise<FrameRender>((resolve, reject) => {
    iframe.addEventListener("load", async () => {
      try {
        const target = iframe.contentDocument;
        if (!target?.querySelector('meta[name="document-mermaid-frame"]')) {
          throw new Error("Mermaid renderer document could not load.");
        }
        const { mermaidFrameModuleUrl } = await import("./mermaidFrameEntry.js");
        if (controller.signal.aborted) return;
        copyReaderFonts(target);
        const script = target.createElement("script");
        script.type = "module";
        script.src = mermaidFrameModuleUrl;
        script.onload = () => {
          const render = (iframe.contentWindow as RendererWindow | null)?.renderDocumentMermaid;
          if (render) resolve(render);
          else reject(new Error("Mermaid renderer did not initialize."));
        };
        script.onerror = () => reject(new Error("Mermaid renderer could not load."));
        target.head.append(script);
      } catch (error) {
        reject(error);
      }
    }, { once: true });
    document.body.append(iframe);
  });
  return { iframe, controller, ready };
}

async function runInFrame(
  renderer: RendererFrame,
  code: string,
  theme: MermaidTheme,
  isCancelled: () => boolean,
) {
  let timer: number | undefined;
  let abort: () => void = () => undefined;
  let initialized = false;
  let timedOut = false;
  try {
    const render = renderer.ready.then((execute) => {
      initialized = true;
      if (isCancelled() || renderer.controller.signal.aborted) {
        throw new Error("Mermaid render cancelled.");
      }
      return execute(`mmd-${counter++}`, code, theme);
    });
    const interrupted = new Promise<never>((_, reject) => {
      abort = () => reject(new Error("Mermaid render cancelled."));
      renderer.controller.signal.addEventListener("abort", abort, { once: true });
      timer = window.setTimeout(() => {
        timedOut = true;
        reject(new Error("Mermaid renderer timed out."));
      }, RENDER_TIMEOUT_MS);
    });
    return await Promise.race([render, interrupted]);
  } finally {
    window.clearTimeout(timer);
    renderer.controller.signal.removeEventListener("abort", abort);
    if (!initialized || timedOut) disposeFrame(renderer);
  }
}

export function renderMermaid(code: string, theme: MermaidTheme, isCancelled: () => boolean) {
  const task = renderQueue.then(async () => {
    if (isCancelled()) throw new Error("Mermaid render cancelled.");
    return runInFrame((frame ??= createFrame()), code, theme, isCancelled);
  });
  // Mermaid's configuration is global within the renderer. Serialize initialize + render
  // so concurrently mounted diagrams cannot borrow each other's theme.
  renderQueue = task.then(() => undefined, () => undefined);
  return task;
}
