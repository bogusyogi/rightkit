import { useEffect, useMemo, useRef, useState, type ComponentProps } from "react";
import { EditorView } from "@codemirror/view";
import { DelimitedTable } from "./DelimitedTable.js";
import { JsonTree } from "./JsonTree.js";
import { TextEditor } from "./TxtEditor.js";
import { txtProfileForPath } from "./txtFormats.js";

type TextEditorProps = ComponentProps<typeof TextEditor>;
type FileView = "text" | "table" | "tree";

/** Opens a text-format file in its matching view (table for CSV/TSV, tree for JSON, Follow for
 *  logs) with a switch back to the original text. Every view here is read-only; the Text view keeps
 *  the editing rules the caller passes in. The file text is never rewritten by a view. */
export function TextFileView(props: TextEditorProps) {
  const { onEditorReady, text, documentPath } = props;
  const profile = useMemo(() => txtProfileForPath(documentPath ?? ""), [documentPath]);
  const structuredView: FileView | null =
    profile.kind === "delimited" ? "table" : profile.kind === "json" ? "tree" : null;
  const [view, setView] = useState<FileView>(structuredView ?? "text");
  const [editor, setEditor] = useState<EditorView | null>(null);
  const [followOn, setFollowOn] = useState(false);
  const [pausedByScroll, setPausedByScroll] = useState(false);
  const followRef = useRef(false);

  const setFollow = (next: boolean) => {
    followRef.current = next;
    setFollowOn(next);
    setPausedByScroll(false);
  };

  const handleEditorReady = (instance: EditorView | null) => {
    setEditor(instance);
    onEditorReady?.(instance);
  };

  // Keep the end of the file in view while Follow is on. Runs after the editor has taken the new text.
  useEffect(() => {
    if (!editor || !followOn) return;
    editor.dispatch({
      effects: EditorView.scrollIntoView(editor.state.doc.length, { y: "end" }),
    });
  }, [editor, followOn, text]);

  // Pause Follow when the reader moves up: a wheel turn up, PageUp, ArrowUp, Ctrl/Cmd+Home, or
  // dragging the scrollbar upward. Programmatic scrolls to the end never count as moving up.
  useEffect(() => {
    if (!editor) return;
    const scroller = editor.scrollDOM;
    const pause = () => {
      if (!followRef.current) return;
      followRef.current = false;
      setFollowOn(false);
      setPausedByScroll(true);
    };
    let lastTop = scroller.scrollTop;
    let dragging = false;
    const onScroll = () => {
      const top = scroller.scrollTop;
      if (dragging && top < lastTop - 1) pause();
      lastTop = top;
    };
    const onWheel = (event: WheelEvent) => {
      if (event.deltaY < 0) pause();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      const jumpsUp =
        event.key === "PageUp" ||
        event.key === "ArrowUp" ||
        (event.key === "Home" && (event.ctrlKey || event.metaKey));
      if (jumpsUp) pause();
    };
    const onPointerDown = () => {
      dragging = true;
    };
    const onPointerEnd = () => {
      dragging = false;
    };
    scroller.addEventListener("scroll", onScroll, { passive: true });
    scroller.addEventListener("wheel", onWheel, { passive: true });
    scroller.addEventListener("keydown", onKeyDown);
    scroller.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("pointerup", onPointerEnd);
    window.addEventListener("pointercancel", onPointerEnd);
    return () => {
      scroller.removeEventListener("scroll", onScroll);
      scroller.removeEventListener("wheel", onWheel);
      scroller.removeEventListener("keydown", onKeyDown);
      scroller.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointerup", onPointerEnd);
      window.removeEventListener("pointercancel", onPointerEnd);
    };
  }, [editor]);

  const viewOptions: [FileView, string][] =
    profile.kind === "delimited"
      ? [
          ["table", "Table"],
          ["text", "Text"],
        ]
      : profile.kind === "json"
        ? [
            ["tree", "Tree"],
            ["text", "Text"],
          ]
        : [];
  const showToolbar = viewOptions.length > 0 || profile.kind === "log";

  return (
    <div className="flex h-full min-h-0 min-w-0 flex-col">
      {showToolbar && (
        <div className="no-print flex shrink-0 flex-wrap items-center gap-3 border-b border-line bg-panel-2 px-3 py-1 text-chrome-xs text-muted">
          {viewOptions.length > 0 && (
            <div role="group" aria-label="File view" className="flex gap-1">
              {viewOptions.map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  aria-pressed={view === id}
                  onClick={() => setView(id)}
                  className={`vr-press vr-focus rounded px-2 py-0.5 hover:bg-panel ${
                    view === id ? "bg-panel text-copper-hi" : "text-muted"
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>
          )}
          {profile.kind === "log" && (
            <div className="flex items-center gap-2">
              <button
                type="button"
                role="switch"
                aria-checked={followOn}
                aria-label="Follow new lines"
                onClick={() => setFollow(!followOn)}
                className="vr-press vr-focus flex items-center gap-2 rounded px-2 py-0.5 hover:bg-panel"
              >
                <span>Follow</span>
                <span aria-hidden="true" className={followOn ? "text-copper-hi" : "text-muted"}>
                  {followOn ? "On" : "Off"}
                </span>
              </button>
              {pausedByScroll && (
                <span role="status" className="text-copper-hi">
                  Paused: you scrolled up. Turn Follow on to return to the end.
                </span>
              )}
            </div>
          )}
        </div>
      )}
      <div className="relative min-h-0 min-w-0 flex-1 overflow-hidden">
        {view === "table" ? (
          <DelimitedTable text={text} delimiter={profile.delimiter} />
        ) : view === "tree" ? (
          <JsonTree text={text} />
        ) : (
          <TextEditor {...props} onEditorReady={handleEditorReady} />
        )}
      </div>
    </div>
  );
}
