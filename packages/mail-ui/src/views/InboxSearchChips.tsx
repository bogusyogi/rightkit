import { Button } from "@rightkit/react-shell/react";
import { INBOX_SEARCH_OPERATORS } from "../models/inboxParts.js";

const CAPTIONS: Record<(typeof INBOX_SEARCH_OPERATORS)[number], string> = {
  "has:attachment": "Has attachment",
  "is:unread": "Unread",
  "is:starred": "Starred",
};

export function InboxSearchChips({
  hasOp,
  query,
  searching,
  toggleOp,
}: {
  hasOp: (op: string) => boolean;
  query: string;
  searching: boolean;
  toggleOp: (op: string) => void;
}) {
  if (!query.trim()) return null;
  return (
    <div className="search-chips">
      {INBOX_SEARCH_OPERATORS.map((op) => (
        <Button variant="ghost"
          key={op}
          className={`chip ${hasOp(op) ? "on" : ""}`}
          onClick={() => toggleOp(op)}
        >
          {CAPTIONS[op]}
        </Button>
      ))}
      <span className="chip-hint">
        {searching ? (
          "Searching..."
        ) : (
          <>
            Try <code>from:</code> <code>to:</code> <code>subject:</code>
          </>
        )}
      </span>
    </div>
  );
}
