// The tab overview's rules: type filtering, search, bulk close and arrow-key roaming. No markup.
import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
} from "react";
import { moveIndex } from "@rightkit/platform-ui/headless";
import type { DocFormat, LoadedDocument } from "@rightkit/document-core/documents/types";
import { pathFolder } from "../sidebar/SidebarPathUtils.js";

/** Type-filter groups — brief: All, PDF, Markdown (md+mdx), Word (docx), Images, HTML, Text.
 *  Formats outside these groups (web previews, unknowns) are reachable through All + search. */
export type TabTypeGroupId = "all" | "pdf" | "md" | "docx" | "image" | "html" | "txt";

export const TAB_TYPE_GROUPS: readonly {
  id: TabTypeGroupId;
  formats: readonly DocFormat[] | null;
}[] = [
  { id: "all", formats: null },
  { id: "pdf", formats: ["pdf"] },
  { id: "md", formats: ["md", "mdx"] },
  { id: "docx", formats: ["docx"] },
  { id: "image", formats: ["image"] },
  { id: "html", formats: ["html"] },
  { id: "txt", formats: ["txt"] },
];

export function useTabOverviewModel({
  docs,
  titleFor,
  isDirty,
  dirtyPaths,
  onActivate,
  onClosePaths,
  onClose,
  returnFocusRef,
}: {
  docs: LoadedDocument[];
  titleFor: (doc: LoadedDocument) => string;
  isDirty: (doc: LoadedDocument) => boolean;
  dirtyPaths: ReadonlySet<string>;
  onActivate: (path: string) => void;
  onClosePaths: (paths: string[]) => void;
  onClose: () => void;
  returnFocusRef: RefObject<HTMLButtonElement | null>;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState("");
  const [typeGroup, setTypeGroup] = useState<TabTypeGroupId>("all");

  // Search field takes focus on open (Popover's auto-focus only targets [role=menuitem]s,
  // which this list deliberately doesn't use — rows stay honest buttons).
  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  // If the opener vanished while we were open, land on the overview button instead of <body>.
  useEffect(
    () => () => {
      if (document.activeElement === document.body) returnFocusRef.current?.focus();
    },
    [returnFocusRef],
  );

  const q = query.trim().toLowerCase();
  const formats = TAB_TYPE_GROUPS.find((g) => g.id === typeGroup)?.formats ?? null;
  const shown = docs.filter((doc) => {
    if (formats && !formats.includes(doc.format)) return false;
    if (!q) return true;
    return (
      titleFor(doc).toLowerCase().includes(q) || pathFolder(doc.path).toLowerCase().includes(q)
    );
  });

  const rows = () => [
    ...(listRef.current?.querySelectorAll<HTMLElement>("[data-vr-ov-row]") ?? []),
  ];

  // ↓/↑ roam between the search field and the row list (clamped, no wrap — first row's ↑
  // returns to the field); Enter in the field opens the first match; Enter on a row is the
  // button's native click (activate + close). Escape is Popover's.
  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const list = rows();
    if (event.key === "ArrowDown") {
      if (!list.length) return;
      event.preventDefault();
      const at = list.indexOf(document.activeElement as HTMLElement);
      list[at < 0 ? 0 : moveIndex(at, list.length, "next", false)]?.focus();
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      const at = list.indexOf(document.activeElement as HTMLElement);
      if (at <= 0) inputRef.current?.focus();
      else list[moveIndex(at, list.length, "prev", false)]?.focus();
      return;
    }
    if (event.key === "Enter" && document.activeElement === inputRef.current && shown.length) {
      event.preventDefault();
      onActivate(shown[0].path);
      onClose();
    }
  };

  const activate = (path: string) => {
    onActivate(path);
    onClose();
  };

  const closeShown = () => {
    onClosePaths(shown.map((d) => d.path));
    onClose();
  };

  // Footer bulk action: only while a filter/search is active AND something matched, with the
  // dirty-count hint when the affected set includes unsaved tabs.
  const filterActive = typeGroup !== "all" || q !== "";
  const dirtyShown = shown.filter((d) => dirtyPaths.has(d.path) || isDirty(d)).length;

  // Type chips with their counts; groups with no open tab are hidden, "all" never is.
  const chips = TAB_TYPE_GROUPS.map((group) => ({
    id: group.id,
    count: group.formats
      ? docs.filter((d) => group.formats?.includes(d.format)).length
      : docs.length,
  })).filter((chip) => chip.id === "all" || chip.count !== 0);

  return {
    inputRef,
    listRef,
    query,
    setQuery,
    typeGroup,
    setTypeGroup,
    chips,
    shown,
    onKeyDown,
    activate,
    closeShown,
    filterActive,
    dirtyShown,
  };
}
