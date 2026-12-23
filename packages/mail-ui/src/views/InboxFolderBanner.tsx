import { Button } from "@rightkit/react-shell/react";
import { inboxFolderBanner } from "../models/inboxParts.js";

export function InboxFolderBanner(props: {
  destructiveOn: boolean;
  emptyFolderFlow: (label: "TRASH" | "SPAM", count: number) => void;
  folder: string;
  listLength: number;
}) {
  const banner = inboxFolderBanner(props);
  if (!banner) return null;
  const isTrash = banner.folder === "trash";
  return (
    <div className="folder-banner">
      <span>
        Messages that have been in {isTrash ? "Trash" : "Spam"} more than 30
        days will be automatically deleted.
      </span>
      <Button variant="ghost"
        className="banner-link"
        title={
          banner.enabled
            ? isTrash
              ? "Permanently delete everything in Trash"
              : "Permanently delete everything in Spam"
            : "Permanent delete is off (safety) - this will be refused until enabled"
        }
        onClick={banner.empty}
      >
        {isTrash ? "Empty Trash now" : "Delete all spam messages now"}
      </Button>
    </div>
  );
}
