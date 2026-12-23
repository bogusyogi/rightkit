// A signature field's draft. It is saved by flush() (wire it to blur), when the component
// unmounts and when `alias` changes: a screen that closes on Escape never blurs the field.
// Pass `alias`, or key the component by alias, so one alias's text is never saved to another.
import { useEffect, useState } from "react";

export interface AliasSignatureDraftOptions {
  alias?: string;
  saved: string;
  onCommit(text: string): void;
}

function start(o: AliasSignatureDraftOptions) {
  return { alias: o.alias, draft: o.saved, committed: o.saved, onCommit: o.onCommit };
}

function commit(held: ReturnType<typeof start>) {
  if (held.draft === held.committed) return;
  held.committed = held.draft;
  held.onCommit(held.draft);
}

export function useAliasSignatureDraft(o: AliasSignatureDraftOptions) {
  // One record per alias. It keeps the onCommit of its own alias, so the flush that runs on a
  // switch saves to the alias the text was typed for.
  const [held, setHeld] = useState(() => start(o));
  const [text, setTextState] = useState(o.saved);
  if (held.alias !== o.alias) {
    setHeld(start(o));
    setTextState(o.saved);
  }
  useEffect(() => {
    if (held.alias === o.alias) held.onCommit = o.onCommit;
  });
  useEffect(() => () => commit(held), [held]);
  return {
    text,
    setText(value: string) {
      held.draft = value;
      setTextState(value);
    },
    flush: () => commit(held),
  };
}
