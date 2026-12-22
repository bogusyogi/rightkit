import type { DocFormat } from "@rightkit/document-core/documents/types";

// Format tile — a rounded square with a short label, coloured from the document-kind tokens
// (--kind-*, --kind-*-ink) so it reads the same in the sidebar, tabs and start page.
type KindToken = "md" | "docx" | "pdf" | "html" | "img" | "data";

const STYLE: Record<DocFormat, { label: string; kind: KindToken }> = {
  pdf: { label: "PDF", kind: "pdf" },
  md: { label: "MD", kind: "md" },
  mdx: { label: "MDX", kind: "md" },
  html: { label: "HTML", kind: "html" },
  docx: { label: "DOCX", kind: "docx" },
  image: { label: "IMG", kind: "img" },
  web: { label: "WEB", kind: "html" },
  txt: { label: "TXT", kind: "data" },
  unknown: { label: "?", kind: "data" },
};

const EXTENSION_LABEL_ALIASES: Record<string, string> = {
  jpeg: "JPG",
  markdown: "MD",
  text: "TXT",
};

const EXTENSIONLESS_LABELS: Record<string, string> = {
  dockerfile: "DOCK",
  makefile: "MAKE",
};

const DOTFILE_LABELS: Record<string, string> = {
  ".env": "ENV",
  ".npmrc": "NPM",
  ".gitignore": "GIT",
  ".gitattributes": "GIT",
  ".editorconfig": "EDIT",
};

function badgeLabelFor(format: DocFormat, path?: string): string {
  if (!path || format === "web" || path.startsWith("untitled:"))
    return STYLE[format]?.label ?? STYLE.txt.label;
  const name = path.split(/[\\/]/).pop()?.toLowerCase() ?? "";
  const dotfile = DOTFILE_LABELS[name];
  if (dotfile) return dotfile;
  const extensionless = EXTENSIONLESS_LABELS[name];
  if (extensionless) return extensionless;
  const ext = name.includes(".") ? (name.split(".").pop() ?? "") : "";
  if (!ext) return STYLE[format]?.label ?? STYLE.txt.label;
  return (EXTENSION_LABEL_ALIASES[ext] ?? ext.toUpperCase()).slice(0, 4);
}

export function FileTypeIcon({
  format,
  path,
  size = 18,
}: {
  format: DocFormat;
  path?: string;
  size?: number;
}) {
  const s = STYLE[format] ?? STYLE.txt;
  const label = badgeLabelFor(format, path);
  // Labels are at most four characters; the font scales with the tile and stops at a legible floor.
  const fontSize = Math.max(5, Math.min(size * 0.34, 10));
  return (
    <span
      aria-label={`${label} file`}
      role="img"
      style={{
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        width: size,
        height: size,
        borderRadius: Math.max(4, size * 0.3),
        background: `var(--kind-${s.kind})`,
        color: `var(--kind-${s.kind}-ink)`,
        fontFamily: '"JetBrains Mono", ui-monospace, monospace',
        fontSize,
        fontWeight: 600,
        lineHeight: 1,
        letterSpacing: "-0.04em",
        whiteSpace: "nowrap",
        overflow: "hidden",
        userSelect: "none",
        flexShrink: 0,
      }}
    >
      {label}
    </span>
  );
}
