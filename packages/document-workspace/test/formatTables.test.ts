// @vitest-environment jsdom
import { EditorView } from "@codemirror/view";
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useTextEditorCommands } from "../src/documents/txt/useTextEditorCommands";

afterEach(cleanup);

it("keeps what is typed while the table formatter loads", async () => {
  const view = new EditorView({ doc: "|a|b|\n|---|---|\n|1|2|\n", parent: document.body });
  const ref = <T>(current: T) => ({ current });
  const { result } = renderHook(() =>
    useTextEditorCommands({
      formatOnSaveRef: ref(false),
      language: "markdown",
      onSaveRef: ref(() => {}),
      readOnlyRef: ref(false),
      setLinkState: () => {},
      setSourceFolded: () => {},
      sourceFolded: false,
      viewRef: ref<EditorView | null>(view),
    }),
  );
  result.current.formatTablesFromEditor();
  view.dispatch({ changes: { from: view.state.doc.length, insert: "typed meanwhile\n" } });
  await vi.waitFor(() => expect(view.state.doc.toString()).toContain("| a   |"), { timeout: 10_000 });
  expect(view.state.doc.toString()).toContain("typed meanwhile");
  view.destroy();
  // Above the wait for the formatter: the default of 5 s ended the test first on a busy machine.
}, 15_000);
