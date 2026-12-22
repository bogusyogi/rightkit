// Start page — centred wordmark, one-line promise built only from FEATURES-backed formats, the
// entry actions (Open primary; New/Paste/Open URL secondary), then a "Recent" row list with path
// and last-opened time. All data is real: recents come from the library DB and open through the
// existing recent-open path (see mapFileEntry in src/state/library.ts).
import type { CSSProperties, ReactNode } from "react";
import { relativeTimeFrom } from "@rightkit/platform-ui";
import { ClipboardText } from "@phosphor-icons/react/dist/icons/ClipboardText";
import { FolderOpen } from "@phosphor-icons/react/dist/icons/FolderOpen";
import { GlobeSimple } from "@phosphor-icons/react/dist/icons/GlobeSimple";
import { NotePencil } from "@phosphor-icons/react/dist/icons/NotePencil";
import { FileTypeIcon } from "../../documents/FileTypeIcon.js";
import type { FileEntry } from "../../state/library.js";
import { isMac, shortcutLabel } from "@rightkit/document-core/platform";

export function StartPage({
  onNew,
  onOpenDialog,
  onOpenUrl,
  onOpenClipboard,
  recents,
  onOpenRecent,
}: {
  onNew: () => void;
  onOpenDialog: () => void;
  onOpenUrl: () => void;
  onOpenClipboard: () => void;
  recents?: FileEntry[];
  onOpenRecent?: (entry: FileEntry) => void;
}) {
  return (
    <div className="vr-start">
      <section className="vr-rise flex w-full min-w-0 max-w-full flex-col items-center">
        <h1 className="[font-family:var(--font-wordmark)] text-[42px] leading-none tracking-[0.01em] text-paper">
          View<span className="text-[color:var(--wordmark-accent)]">Right</span>
        </h1>
        <p className="mt-3 max-w-[440px] text-balance font-sans text-sm leading-relaxed text-muted">
          Open Markdown, text, HTML, Word documents, images and PDFs. Files stay on this computer.
        </p>
        <div className="vr-start-open mt-6">
          <StartAction
            primary
            label="Open…"
            hint="Ctrl+O"
            onClick={onOpenDialog}
            icon={<FolderOpen size={15} weight="regular" aria-hidden />}
          />
          <p className="vr-start-drop">Drop files anywhere to open them</p>
        </div>
        <div className="vr-start-quick mt-4">
          <StartAction
            label="New document"
            hint="Ctrl+N"
            // Bare call — passing the click event through would land it in the format arg.
            onClick={() => onNew()}
            icon={<NotePencil size={15} weight="regular" aria-hidden />}
          />
          <StartAction
            label="Paste"
            hint="Ctrl+Shift+V"
            onClick={onOpenClipboard}
            icon={<ClipboardText size={15} weight="regular" aria-hidden />}
          />
          <StartAction
            label="Open URL…"
            onClick={onOpenUrl}
            icon={<GlobeSimple size={15} weight="regular" aria-hidden />}
          />
        </div>
      </section>
      <section
        className="vr-rise vr-start-recent"
        style={{ "--rise-delay": "90ms" } as CSSProperties}
      >
        <h2 className="vr-start-heading">Recent</h2>
        {recents && recents.length > 0 && onOpenRecent ? (
          <ul className="vr-start-list">
            {recents.slice(0, 8).map((entry) => (
              <li key={entry.displayPath ?? entry.token}>
                <RecentRow entry={entry} onOpen={() => onOpenRecent(entry)} />
              </li>
            ))}
          </ul>
        ) : (
          <p className="vr-start-empty">Recently opened files appear here.</p>
        )}
      </section>
    </div>
  );
}

// aria-keyshortcuts wants UI Events key names — "Ctrl" isn't one, and the actual modifier on
// macOS is Meta (the same mapping shortcutLabel renders as ⌘).
// Hints are authored in Windows vocabulary ("Ctrl+Shift+V"); convert to a canonical chord.
function hintChord(hint: string): string {
  return hint.toLowerCase().replace(/\bctrl\b/g, "mod");
}

function keyShortcutsAttr(hint: string): string {
  return hint
    .split("+")
    .map((part) => {
      const key = part.trim();
      if (key === "Ctrl" || key === "Control") return isMac() ? "Meta" : "Control";
      return key;
    })
    .join("+");
}

function StartAction({
  icon,
  label,
  hint,
  onClick,
  primary = false,
}: {
  icon: ReactNode;
  label: string;
  hint?: string;
  onClick: () => void;
  primary?: boolean;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={hint ? `${label} (${shortcutLabel(hintChord(hint))})` : label}
      aria-keyshortcuts={hint ? keyShortcutsAttr(hint) : undefined}
      className={`vr-press vr-focus ${primary ? "vr-start-primary" : "vr-start-quiet"}`}
    >
      {icon}
      {label}
      {hint ? (
        <kbd aria-hidden className="vr-start-kbd">
          {shortcutLabel(hintChord(hint))}
        </kbd>
      ) : null}
    </button>
  );
}

/** Recents row time: the owner's relative text for the first week, then a short date. */
function recentTimeLabel(openedAt: number | undefined): string | null {
  if (!openedAt) return null;
  if (Date.now() - openedAt >= 7 * 86_400_000) {
    return new Date(openedAt).toLocaleDateString(undefined, { month: "short", day: "numeric" });
  }
  return relativeTimeFrom(openedAt);
}

// Recent row: format icon, file name, the full path (mono, truncated), last-opened time.
function RecentRow({ entry, onOpen }: { entry: FileEntry; onOpen: () => void }) {
  const time = recentTimeLabel(entry.openedAt);
  return (
    <button
      type="button"
      onClick={onOpen}
      title={entry.displayPath ?? entry.displayName}
      aria-label={`Open ${entry.displayName}`}
      className="vr-press vr-focus vr-recent-row"
    >
      {/* The icon carries its own role="img"+label; the button's aria-label already names the file. */}
      <span aria-hidden className="vr-recent-tile">
        <FileTypeIcon format={entry.format} path={entry.displayPath ?? entry.displayName} size={16} />
      </span>
      <span className="vr-recent-name">{entry.displayName}</span>
      <span className="vr-recent-path">{entry.displayPath}</span>
      {time && <span className="vr-recent-time">{time}</span>}
    </button>
  );
}
