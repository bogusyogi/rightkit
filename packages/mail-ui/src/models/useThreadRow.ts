// What one row of the thread list shows and does.
import type { DragEvent, KeyboardEvent, MouseEvent } from "react";
import { relativeTimeFrom } from "@rightkit/platform-ui";
import { useAppStore } from "../store/index.js";
import { colorFor, initialOf, threadSenders } from "../lib/mail.js";
import { splitHighlightSentinels } from "../lib/highlightSnippet.js";
import type { Thread } from "../lib/ipc.js";
import { mailHost } from "../lib/host.js";

export type HighlightSegment = { text: string; matched: boolean };

function searchTerms(query: string): string[] {
  return query
    .split(/\s+/)
    .filter((token) => !token.includes(":"))
    .map((token) => token.replace(/["*()]/g, "").trim())
    .filter((token) => token.length > 0);
}

// Compile the highlight regex once per query instead of on every row render.
const highlightRegexCache = new Map<string, { pattern: RegExp; terms: string[] } | null>();

function getHighlightPattern(query: string): { pattern: RegExp; terms: string[] } | null {
  if (highlightRegexCache.has(query)) return highlightRegexCache.get(query)!;
  const terms = searchTerms(query);
  if (terms.length === 0) {
    highlightRegexCache.set(query, null);
    return null;
  }
  const pattern = new RegExp( // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp
    `(${terms.map((term) => term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})`,
    "ig",
  );
  const result = { pattern, terms };
  highlightRegexCache.set(query, result);
  return result;
}

/** Split text into the parts that match the query's words and the parts that do not. */
export function highlightSegments(text: string, query: string): HighlightSegment[] {
  if (!text) return [];
  const cached = getHighlightPattern(query);
  if (!cached) return [{ text, matched: false }];
  const { pattern, terms } = cached;
  pattern.lastIndex = 0;
  return text.split(pattern).map((part) => ({
    text: part,
    matched: terms.some((term) => part.localeCompare(term, undefined, { sensitivity: "accent" }) === 0),
  }));
}

export interface ThreadRowOptions {
  /** Name of a label chip, or "" to hide it (useInboxModel().labelNameOf). */
  labelNameOf: (id: string) => string;
  onOpenAttachment: (t: Thread, name: string) => void;
  openingAttachmentKey: string | null;
  query: string;
}

export function useThreadRow(t: Thread, { labelNameOf, onOpenAttachment, openingAttachmentKey, query }: ThreadRowOptions) {
  const openThreadView = useAppStore((s) => s.openThreadView);
  const setCtx = useAppStore((s) => s.setCtx);
  const toggleSelect = useAppStore((s) => s.toggleSelect);
  const toggleStarRow = useAppStore((s) => s.toggleStarRow);
  const snippet = t.matching_message_excerpt || t.snippet;
  // The server's snippet carries its own match spans (it reflects stemmed and tokenized hits the
  // local matcher cannot see), so it wins. It is split into segments, never inserted as markup.
  const serverSnippet = t.matching_message_snippet;
  return {
    subject: highlightSegments(t.subject, query),
    /** The name a row opens by: its subject, or the sender when there is none. The words around it are the app's. */
    openName: t.subject || t.from_name,
    senders: threadSenders(t.participants, t.from_name),
    /** 0 when there is only one message. */
    messageCount: t.message_count > 1 ? t.message_count : 0,
    chips: t.labels.slice(0, 2).flatMap((id) => {
      const name = labelNameOf(id);
      return name && name !== id ? [{ id, name }] : [];
    }),
    snippet: !snippet
      ? null
      : serverSnippet
        ? (splitHighlightSentinels(serverSnippet) as HighlightSegment[])
        : highlightSegments(snippet, query),
    /** Number of matching messages when a search found more than one, else 0. */
    matchCount: query.trim() && (t.match_count ?? 0) > 1 ? (t.match_count ?? 0) : 0,
    hasAttachments: t.attachment_names.length > 0,
    /** True when the thread has attachments whose names are not known. */
    unnamedAttachments: t.has_attachments && t.attachment_names.length === 0,
    attachments: t.attachment_names.slice(0, 2).map((name) => ({
      name,
      opening: openingAttachmentKey === `${t.account_id}:${t.thread_id}:${name}`,
      open(e: MouseEvent) {
        e.preventDefault();
        e.stopPropagation();
        onOpenAttachment(t, name);
      },
    })),
    moreAttachments: Math.max(0, t.attachment_names.length - 2),
    time: relativeTimeFrom(t.last_message_at),
    initial: initialOf(t.from_name),
    avatarColor: colorFor(t.from_name),
    open: () => openThreadView(t),
    toggleSelected: () => toggleSelect(t),
    toggleStar: () => toggleStarRow(t),
    openContextMenu(e: MouseEvent) {
      e.preventDefault();
      e.stopPropagation();
      setCtx({ x: e.clientX, y: e.clientY, kind: "thread", t });
    },
    onDragStart(e: DragEvent) {
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData(
        mailHost().threadDragType,
        JSON.stringify({ account_id: t.account_id, thread_id: t.thread_id }),
      );
      e.dataTransfer.setData("text/plain", t.subject || t.from_name);
    },
    /** For the checkbox, star and attachment controls, so their keys never open the row. */
    stopKeys: (e: KeyboardEvent) => e.stopPropagation(),
    /** For the zone around those controls, so a click beside one does not open the row. */
    stopClicks: (e: MouseEvent) => e.stopPropagation(),
  };
}
