import { Button, IconButton, Select, Checkbox } from "@rightkit/react-shell/react";
import Icon from "../components/Icons.js";
import { inboxToolbarModel, type InboxToolbarInput } from "../models/inboxParts.js";

/** One toolbar button. */
function ToolbarButton({
  title,
  icon,
  onClick,
  danger,
}: {
  title: string;
  icon: string;
  onClick: () => void;
  danger?: boolean;
}) {
  return (
    <IconButton
      className={danger ? "text-mr-danger" : undefined}
      label={title}
      onClick={onClick}
    >
      <Icon name={icon} size={17} />
    </IconButton>
  );
}

const TITLES: Record<string, string> = {
  delete_drafts: "Discard drafts (permanently delete)",
  untrash: "Restore to Inbox",
  unspam: "Not spam (move to Inbox)",
  unsnooze: "Move to Inbox (unsnooze)",
  unarchive: "Move to Inbox",
  archive: "Archive",
  spam: "Report spam",
  trash: "Delete (move to Trash)",
  read: "Mark read",
  unread: "Mark unread",
  star: "Star",
  unstar: "Remove star",
  mute: "Mute conversation",
};

const ICONS: Record<string, string> = {
  delete_drafts: "file-x",
  untrash: "inbox",
  unspam: "inbox",
  unsnooze: "inbox",
  unarchive: "inbox",
  archive: "archive",
  spam: "spam",
  trash: "trash",
  read: "mailOpen",
  unread: "mailClosed",
  star: "star",
  unstar: "star",
  mute: "bell-off",
};

export function InboxToolbar(props: InboxToolbarInput) {
  // The buttons and their order come from the folder (lib/folderActions.ts).
  const toolbar = inboxToolbarModel(props);
  const { selection, deleteForever, page } = toolbar;

  return (
    <div className="list-head sticky top-0 z-[6] flex min-h-10 items-center gap-[3px] border-b border-mr-line bg-mr-panel-2 px-3 py-1">
      <Checkbox
        className="mr-1.5"
        label={<span className="sr-only">{selection.all ? "Deselect all" : "Select all"}</span>}
        checked={selection.all}
        indeterminate={selection.partial}
        onChange={selection.toggleAll}
      />
      <IconButton
        label="Refresh"
        disabled={toolbar.refresh.disabled}
        onClick={toolbar.refresh.run}
      >
        <Icon name="refresh" size={17} />
      </IconButton>
      <span className="ibtn-sep" />
      {selection.some && (
        <>
          {toolbar.actions.map((a) => (
            <ToolbarButton
              key={a.id}
              title={TITLES[a.id] ?? a.id}
              icon={ICONS[a.id] ?? "trash"}
              danger={a.id === "delete_drafts"}
              onClick={a.run}
            />
          ))}
          {/* Trash / Spam also get the "Delete forever" control. The delete itself is gated by the
              safety flag and is refused while that is off. */}
          {deleteForever && (
            <IconButton className="text-mr-danger"
              label={
                deleteForever.enabled
                  ? "Delete forever"
                  : "Delete forever - off by safety flag, will be refused"
              }
              onClick={deleteForever.run}
            >
              <Icon name="octagon-x" size={17} />
            </IconButton>
          )}
        </>
      )}
      {selection.some && (
        <>
          <span className="bulk-count">{selection.count} selected</span>
          <Button variant="ghost" size="sm" onClick={selection.clear}>
            Clear
          </Button>
        </>
      )}
      <div className="list-head-right ml-auto flex items-center gap-1.5">
        <Button
          variant="ghost"
          size="sm"
          className={toolbar.unreadOnly ? "unread-toggle font-semibold text-mr-copper-hi" : "unread-toggle"}
          title="Show only unread"
          onClick={toolbar.toggleUnreadOnly}
        >
          {toolbar.unreadOnly ? "Unread ✓" : "Unread"}
        </Button>
        <Select
          className="sort-select"
          value={toolbar.sort.value}
          label="Sort"
          options={[
            { value: "newest", label: "Newest first" },
            { value: "oldest", label: "Oldest first" },
          ]}
          onChange={toolbar.sort.set}
        />
        <span className="page-count ml-2.5 min-w-[86px] whitespace-nowrap text-right font-mr-mono text-xs tabular-nums text-mr-muted-2">
          {page.from ? `${page.from}-${page.to}` : "0"} of {page.total}
        </span>
        <IconButton label="Previous page" disabled>
          <Icon name="chevron-left" size={17} />
        </IconButton>
        <IconButton
          label="Load older"
          disabled={toolbar.older.disabled}
          onClick={toolbar.older.load}
        >
          <Icon name="chevron-right" size={17} />
        </IconButton>
      </div>
    </div>
  );
}
