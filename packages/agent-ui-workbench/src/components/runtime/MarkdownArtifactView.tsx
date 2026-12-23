// D14 — MarkdownArtifactView.
//
// This is the persistent document surface for a workspace Markdown artifact.
// It follows the Hermes Agent preview contract: a rendered/source switch,
// refresh, and explicit reveal action. the host app existing MarkdownText
// renderer supplies the richer safe React Markdown grammar used by the
// transcript; raw HTML is never injected into the document.

import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import type { ComponentType } from "react";
import { useMarkdownArtifact } from "./markdownArtifact.js";
import LazyMarkdownText from "../workbench/LazyMarkdownText.js";

export type MarkdownArtifactViewLook = {
  status: string;
  toggle: string;
  refresh: string;
  reveal: string;
};

const presentMarkdownArtifactViewLook: MarkdownArtifactViewLook = {
  status:
    "ml-auto text-[10px] text-text-3",
  toggle:
    "cr-control-pill inline-flex h-7 cursor-pointer items-center rounded-md border border-line bg-panel px-2 text-[11px] font-medium text-text hover:border-accent/60 hover:text-accent focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60",
  refresh:
    "cr-control-pill inline-flex h-7 cursor-pointer items-center rounded-md border border-line bg-panel px-2 text-[11px] font-medium text-text hover:border-accent/60 hover:text-accent focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60 disabled:cursor-not-allowed disabled:opacity-50",
  reveal:
    "cr-control-pill inline-flex h-7 cursor-pointer items-center rounded-md border border-line bg-panel px-2 text-[11px] font-medium text-text hover:border-accent/60 hover:text-accent focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60",
};

export interface MarkdownArtifactViewProps {
  config: DaemonConfig | null;
  workspaceRoot: string;
  /** Any artifact/document descriptor with a workspace-relative path. */
  artifact: {
    path: string;
    kind?: string;
    title?: string | null;
  };
  /** Default mode on first render. Defaults to "rendered". */
  defaultMode?: "rendered" | "source";
  onReveal?: (path: string) => void;
}

export default function MarkdownArtifactView({
  config,
  workspaceRoot,
  artifact,
  defaultMode = "rendered",
  onReveal,
  look,
  markdown: MarkdownText = LazyMarkdownText,
}: MarkdownArtifactViewProps & {
  look?: Partial<MarkdownArtifactViewLook>;
  markdown?: ComponentType<{ text: string }>;
}) {
  const l = { ...presentMarkdownArtifactViewLook, ...look };
  const path = artifact.path;
  const { mode, toggleMode, status, response, reason, refresh, handleReveal, hasFile, source } =
    useMarkdownArtifact({ config, workspaceRoot, path, defaultMode, onReveal });

  const statusLabel =
    status === "loading"
      ? "Loading…"
      : status === "error"
        ? (reason ?? "Failed to read")
        : status === "unsupported"
          ? response?.kind === "binary"
            ? "Binary"
            : response?.kind === "tooLarge"
              ? "Too large"
              : "Unsupported"
          : hasFile
            ? "Ready"
            : "Not loaded";

  return (
    <section
      aria-label="Markdown artifact"
      data-testid="markdown-artifact"
      className="flex h-full min-h-0 flex-col"
    >
      <header className="flex flex-none items-center gap-2 border-b border-line px-3 py-2 text-[12px] text-text-2">
        <span className="truncate font-mono" data-testid="markdown-artifact-title">
          {artifact.title ?? path}
        </span>
        <span className={l.status} role="status" aria-live="polite">
          {statusLabel}
        </span>
        <button
          type="button"
          onClick={toggleMode}
          data-testid="markdown-artifact-toggle"
          aria-label={`Show ${mode === "rendered" ? "source" : "rendered"} Markdown`}
          aria-pressed={mode === "source"}
          className={l.toggle}
        >
          {mode === "rendered" ? "Source" : "Rendered"}
        </button>
        <button
          type="button"
          onClick={handleReveal}
          disabled={!path.trim()}
          data-testid="markdown-artifact-reveal"
          className={l.refresh}
        >
          Reveal
        </button>
        <button
          type="button"
          onClick={() => void refresh()}
          data-testid="markdown-artifact-refresh"
          className={l.reveal}
        >
          Refresh
        </button>
      </header>

      <div className="min-h-0 flex-1 overflow-y-auto" data-testid="markdown-artifact-body">
        {!hasFile ? (
          <div className="px-3 py-4 text-[12px] text-text-2">
            {status === "error" ? (reason ?? "Failed to read") : "Loading artifact…"}
          </div>
        ) : mode === "rendered" ? (
          <article
            className="mx-auto max-w-3xl px-6 py-6 text-[13px] leading-relaxed text-text"
            data-testid="markdown-artifact-rendered"
          >
            {source.trim() ? <MarkdownText text={source} /> : <p className="text-text-3">(empty document)</p>}
          </article>
        ) : (
          <pre
            className="block whitespace-pre-wrap break-words px-4 py-4 font-mono text-[12px] leading-relaxed text-text"
            data-testid="markdown-artifact-source"
          >
            {source}
          </pre>
        )}
      </div>
    </section>
  );
}

export { parseMarkdown, sanitizeHref } from "./markdownArtifact.js";
