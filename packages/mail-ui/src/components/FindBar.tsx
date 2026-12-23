// Find-in-page bar (ported from ReadRight, restyled for the host app). Read-only —
// searches the open conversation via the thread-wide SearchProvider. The behaviour is
// useFindBar's.
import { IconButton, Input } from "@rightkit/react-shell/react";
import { useFindBar } from "../models/useFindBar.js";
import type { SearchProvider } from "../lib/searchUtils.js";

export function FindBar({
  provider,
  onClose,
}: {
  provider: SearchProvider | null;
  onClose: () => void;
}) {
  const find = useFindBar({ provider, onClose });

  return (
    <div className="findbar" role="search">
      <Input
        ref={find.inputRef}
        className="findbar-input"
        type="text"
        value={find.query}
        placeholder="Find in conversation…"
        onChange={(e) => find.setQuery(e.target.value)}
        onKeyDown={find.onInputKeyDown}
      />
      <IconButton label="Match case" pressed={find.matchCase} onClick={find.toggleMatchCase}>
        Aa
      </IconButton>
      <IconButton label="Whole word" pressed={find.wholeWord} onClick={find.toggleWholeWord}>
        W
      </IconButton>
      <span className="findbar-count">
        {`${find.position}/${find.count}`}
      </span>
      <IconButton label="Previous (Shift+Enter)" disabled={find.count === 0} onClick={find.previous}>
        ↑
      </IconButton>
      <IconButton label="Next (Enter)" disabled={find.count === 0} onClick={find.next}>
        ↓
      </IconButton>
      <IconButton label="Close (Esc)" onClick={find.close}>
        ✕
      </IconButton>
    </div>
  );
}
