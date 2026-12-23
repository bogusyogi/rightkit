import { useCallback, useEffect, useState } from "react";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import { useWorkspaceFile } from "@rightkit/agent-ui-hooks/hooks/useWorkspaceFile";
import { registerShortcut } from "@rightkit/agent-ui-core/lib/shortcuts/dispatcher";

export type MarkdownViewMode = "rendered" | "source";

export interface UseMarkdownArtifactOptions {
  config: DaemonConfig | null;
  workspaceRoot: string;
  path: string;
  defaultMode?: MarkdownViewMode;
  onReveal?: (path: string) => void;
}

/** Loading, the rendered/source switch and its chord, and reveal for a workspace Markdown file. */
export function useMarkdownArtifact({
  config,
  workspaceRoot,
  path,
  defaultMode = "rendered",
  onReveal,
}: UseMarkdownArtifactOptions) {
  const [mode, setMode] = useState<MarkdownViewMode>(defaultMode);
  const { status, response, reason, refresh } = useWorkspaceFile({
    config,
    workspaceRoot,
    path,
  });

  const toggleMode = useCallback(
    () => setMode((current) => (current === "rendered" ? "source" : "rendered")),
    [],
  );

  // Ctrl or Meta (either, or both) with Shift; other modifiers ignored; no composing or
  // defaultPrevented guard. A held key does not repeat the toggle.
  useEffect(
    () =>
      registerShortcut({
        id: "markdown.toggle_view",
        chord: "ctrlormeta+shift+m",
        label: "Toggle Markdown source",
        hidden: true,
        ignoreExtraModifiers: true,
        allowComposing: true,
        allowDefaultPrevented: true,
        run: () => {
          toggleMode();
          return true;
        },
      }),
    [toggleMode],
  );

  const handleReveal = useCallback(() => onReveal?.(path), [onReveal, path]);
  const hasFile = response?.kind === "file" && response.content !== null;
  const source = hasFile ? response.content ?? "" : "";

  return { mode, toggleMode, status, response, reason, refresh, handleReveal, hasFile, source };
}

export interface MarkdownBlock {
  kind: "heading" | "paragraph" | "list" | "code" | "quote";
  text: string;
  level?: number;
  items?: string[];
  lang?: string;
}

export function parseMarkdown(input: string): MarkdownBlock[] {
  const lines = input.split(/\r?\n/);
  const blocks: MarkdownBlock[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i += 1;
      continue;
    }
    const headingMatch = /^(#{1,6})\s+(.+)$/.exec(line);
    if (headingMatch) {
      blocks.push({ kind: "heading", level: headingMatch[1].length, text: headingMatch[2].trim() });
      i += 1;
      continue;
    }
    if (line.startsWith("```")) {
      const lang = line.slice(3).trim();
      const start = i + 1;
      let end = start;
      while (end < lines.length && !lines[end].startsWith("```")) end += 1;
      blocks.push({ kind: "code", text: lines.slice(start, end).join("\n"), lang });
      i = end < lines.length ? end + 1 : end;
      continue;
    }
    if (/^[-*+]\s+/.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^[-*+]\s+/.test(lines[i])) {
        items.push(lines[i].replace(/^[-*+]\s+/, "").trim());
        i += 1;
      }
      blocks.push({ kind: "list", text: "", items });
      continue;
    }
    if (line.startsWith(">")) {
      blocks.push({ kind: "quote", text: line.replace(/^>\s*/, "").trim() });
      i += 1;
      continue;
    }
    const paragraph: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() &&
      !/^(#{1,6})\s+/.test(lines[i]) &&
      !lines[i].startsWith("```") &&
      !/^[-*+]\s+/.test(lines[i]) &&
      !lines[i].startsWith(">")
    ) {
      paragraph.push(lines[i]);
      i += 1;
    }
    blocks.push({ kind: "paragraph", text: paragraph.join(" ") });
  }
  return blocks;
}

const SAFE_HREF_PROTOCOLS = new Set(["http:", "https:", "mailto:"]);

export function sanitizeHref(href: string): string | null {
  const trimmed = href.trim();
  if (!trimmed || [...trimmed].some((char) => char.charCodeAt(0) <= 31 || char.charCodeAt(0) === 127 || /\s/.test(char))) {
    return null;
  }
  const lower = trimmed.toLowerCase();
  if (["javascript:", "data:", "vbscript:", "file:", "blob:", "about:", "chrome:", "ms-appx:", "ms-appx-web:"]
    .some((blocked) => lower.startsWith(blocked))) {
    return null;
  }
  if (trimmed.startsWith("/") || trimmed.startsWith("#")) return trimmed;
  const colon = trimmed.indexOf(":");
  if (colon < 0) {
    return /^[A-Za-z0-9._~%-]+(?:\/[A-Za-z0-9._~%-]*)*$/.test(trimmed) ? trimmed : null;
  }
  return SAFE_HREF_PROTOCOLS.has(lower.slice(0, colon + 1)) ? trimmed : null;
}
