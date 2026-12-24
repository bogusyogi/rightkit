import { useEffect, useRef, type RefObject } from "react";
import type { ShortcutDef } from "@rightkit/react-shell";

/**
 * Editor key bindings. The chords are authored once here, the host names them, and they are registered on the
 * shell's shortcut registry (by DesktopWorkspace), so Settings and the shortcut help list the
 * real bindings. The timeline that is on screen supplies the actions through
 * `useEditorKeys`; with none mounted, or focus outside it, a press is left to the page.
 */
export type EditorKeyId =
  | "undo"
  | "redo"
  | "redoY"
  | "stepBack"
  | "stepForward"
  | "shuttleBack"
  | "pause"
  | "shuttleForward"
  | "remove"
  | "split";

/** An action returns `false` when it did not handle the key, so the page default still runs. */
export type EditorKeyHandlers = Partial<Record<EditorKeyId, (event: KeyboardEvent) => void | boolean>>;

const BINDINGS: { id: EditorKeyId; chord: string | string[]; hidden?: boolean }[] = [
  { id: "undo", chord: "mod+z" },
  { id: "redo", chord: "shift+mod+z" },
  { id: "redoY", chord: "mod+y", hidden: true },
  { id: "stepBack", chord: "left" },
  { id: "stepForward", chord: "right" },
  { id: "shuttleBack", chord: "j" },
  { id: "pause", chord: "k" },
  { id: "shuttleForward", chord: "l" },
  { id: "remove", chord: ["backspace", "delete"] },
  { id: "split", chord: "s" },
];

interface ActiveEditor {
  handlers: () => EditorKeyHandlers;
  inScope: () => boolean;
}

let active: ActiveEditor | null = null;

/** The registry definitions for the editor keys (register once, at the workspace). */
export function editorShortcuts({ group, labels }: { group: string; labels: Record<EditorKeyId, string> }): ShortcutDef[] {
  return BINDINGS.map(({ id, chord, hidden }) => ({
    id: `cr.editor.${id}`,
    chord,
    label: labels[id],
    group,
    hidden,
    when: () => active !== null && active.inScope() && active.handlers()[id] !== undefined,
    run: (event) => active?.handlers()[id]?.(event),
  }));
}

/** Makes this editor the one the keys act on while focus is inside `scope`. */
export function useEditorKeys(scope: RefObject<HTMLElement | null>, handlers: EditorKeyHandlers) {
  const latest = useRef(handlers);
  latest.current = handlers;
  useEffect(() => {
    const entry: ActiveEditor = {
      handlers: () => latest.current,
      inScope: () => scope.current?.contains(document.activeElement) ?? false,
    };
    active = entry;
    return () => {
      if (active === entry) active = null;
    };
  }, [scope]);
}
