import { Button, EmptyState } from "@rightkit/react-shell/react";
import { FOLDERS } from "../lib/mail.js";
import { inboxEmptyState, type InboxEmptyStateInput } from "../models/inboxParts.js";

export function InboxEmptyState(props: InboxEmptyStateInput) {
  const { kind, query, folder, action } = inboxEmptyState(props);
  const message = {
    "no-results": `No results for "${query}".`,
    "no-unread": "No unread messages here.",
    "no-account": "No account connected yet.",
    "no-mail": "No mail yet - sync to pull your inbox.",
    "needs-credentials": "Add your Google credentials to get started.",
    "folder-empty": `No messages in ${FOLDERS.find((f) => f.key === folder)?.name ?? "this folder"}.`,
  }[kind];
  const caption = action && {
    "show-all": "Show all mail",
    "open-settings": "Open Settings",
    connect: action.busy ? "Waiting for browser..." : "Connect Google",
    sync: action.busy ? "Syncing..." : "Sync now",
  }[action.id];
  return (
    <EmptyState
      title={message}
      action={
        action && (
          <>
            <Button variant="primary" disabled={action.disabled} onClick={action.run}>
              {caption}
            </Button>
          </>
        )
      }
    />
  );
}
