import { useComposerStore } from "@rightkit/agent-ui-core/state/composerStore";

/** Puts a message's text into the composer ahead of the unsent draft, which is kept. */
export function prependToDraft(text: string) {
  const current = useComposerStore.getState();
  const { composer, promptHistory, promptHistoryIndex, promptHistoryDraft } = current;
  // While an earlier prompt is recalled unchanged, the unsent draft is the one history holds.
  const recalled = promptHistoryIndex !== null && composer === promptHistory[promptHistoryIndex];
  const draft = recalled ? promptHistoryDraft : composer;
  current.changeComposer([text, draft].filter(Boolean).join("\n"));
}
