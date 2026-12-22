import { useRef } from "react";
import { Button, ContextMenu, IconButton, Popover, type MenuItem, Input } from "@rightkit/react-shell/react";
import Icon from "../components/Icons.js";
import { useReaderToolbar } from "../models/useReaderToolbar.js";

export function ReaderToolbar() {
  const labelWrapRef = useRef<HTMLDivElement>(null);
  const moveWrapRef = useRef<HTMLDivElement>(null);
  const toolbar = useReaderToolbar();
  const { images, mute, labelPicker, movePicker, position, previous, next } = toolbar;

  return (
    <div className="reader-bar">
      <div className="reader-actions">
        <IconButton label="Back to list" onClick={toolbar.back}>
          <Icon name="back" size={18} />
        </IconButton>
        <span className="ibtn-sep" />
        {toolbar.actions.map(({ id, pressed, run }) => {
          switch (id) {
            case "delete_drafts":
              return (
                <IconButton className="text-mr-danger"
                  key={id}
                  label="Discard draft (permanently delete)"
                  onClick={run}
                >
                  <Icon name="file-x" size={17} />
                </IconButton>
              );
            case "trash":
              return (
                <IconButton
                  key={id}
                  label="Delete (move to Trash)"
                  onClick={run}
                >
                  <Icon name="trash" size={17} />
                </IconButton>
              );
            case "untrash":
              return (
                <IconButton
                  key={id}
                  label="Restore to Inbox"
                  onClick={run}
                >
                  <Icon name="inbox" size={17} />
                </IconButton>
              );
            case "unspam":
              return (
                <IconButton
                  key={id}
                  label="Not spam (move to Inbox)"
                  onClick={run}
                >
                  <Icon name="inbox" size={17} />
                </IconButton>
              );
            case "unsnooze":
              return (
                <IconButton
                  key={id}
                  label="Move to Inbox (unsnooze)"
                  onClick={run}
                >
                  <Icon name="inbox" size={17} />
                </IconButton>
              );
            case "unarchive":
              return (
                <IconButton
                  key={id}
                  label="Move to Inbox"
                  onClick={run}
                >
                  <Icon name="inbox" size={17} />
                </IconButton>
              );
            case "archive":
              return (
                <IconButton
                  key={id}
                  label="Archive"
                  onClick={run}
                >
                  <Icon name="archive" size={17} />
                </IconButton>
              );
            case "spam":
              return (
                <IconButton
                  key={id}
                  label="Report spam"
                  onClick={run}
                >
                  <Icon name="spam" size={17} />
                </IconButton>
              );
            case "mark_unread":
              return (
                <IconButton
                  key={id}
                  label="Mark unread"
                  onClick={run}
                >
                  <Icon name="mailClosed" size={17} />
                </IconButton>
              );
            case "important":
              return (
                <IconButton pressed={pressed}
                  key={id}
                  label={pressed ? "Marked important (click to toggle off)" : "Mark important"}
                  onClick={run}
                >
                  <Icon name="flag" size={17} />
                </IconButton>
              );
            default:
              return null;
          }
        })}
        <IconButton pressed={images.on}
          label={images.on ? "Hide remote images" : "Display remote images"}
          onClick={images.toggle}
        >
          <Icon name="mailOpen" size={17} />
          <span className="ibtn-label">Images</span>
        </IconButton>
        <IconButton
          pressed={mute.muted}
          label={mute.muted ? "Unmute conversation" : "Mute conversation"}
          onClick={mute.toggle}
        >
          <Icon name="bell-off" size={17} />
          <span className="ibtn-label">{mute.muted ? "Muted" : "Mute"}</span>
        </IconButton>
        <IconButton
          label="Add this conversation to Google Tasks"
          onClick={toolbar.addTask}
        >
          <Icon name="check" size={17} />
          <span className="ibtn-label">Task</span>
        </IconButton>
        {labelPicker && (
          <div className="more-wrap" ref={labelWrapRef}>
            <IconButton
              pressed={labelPicker.open}
              label="Label"
              onClick={labelPicker.toggle}
            >
              <Icon name="tag" size={17} />
            </IconButton>
            {labelPicker.open && labelWrapRef.current && (
              <ContextMenu
                anchor={labelWrapRef.current}
                items={labelPicker.items.map<MenuItem>((l) => ({
                  id: l.id,
                  label: l.name,
                  checked: l.checked,
                  run: l.toggle,
                }))}
                onClose={labelPicker.close}
                label="Label as"
              />
            )}
          </div>
        )}
        {movePicker && (
          <div className="more-wrap" ref={moveWrapRef}>
            <IconButton
              pressed={movePicker.open}
              label="Move to"
              onClick={movePicker.toggle}
            >
              <Icon name="folder" size={17} />
              <span className="ibtn-label">Move</span>
            </IconButton>
            {movePicker.open && moveWrapRef.current && (
              <Popover anchor={moveWrapRef.current} onClose={movePicker.close} label="Move to">
                <div className="px-2 py-1 text-xs font-semibold text-mr-muted">Move to</div>
                <Input
                  className="move-filter"
                  placeholder="Filter labels..."
                  value={movePicker.filter}
                  autoFocus
                  onChange={(e) => movePicker.setFilter(e.target.value)}
                />
                {movePicker.items.map((l) => (
                  <Button variant="ghost" size="sm" key={l.id} onClick={l.run}>
                    {l.name}
                  </Button>
                ))}
              </Popover>
            )}
          </div>
        )}
      </div>
      <div className="reader-nav">
        {position && (
          <span className="rnav-count">
            {position.index} of {position.total}
          </span>
        )}
        <IconButton label="Previous" disabled={previous.disabled} onClick={previous.run}>
          ‹
        </IconButton>
        <IconButton
          label="Next"
          disabled={next.disabled}
          onClick={next.run}
        >
          ›
        </IconButton>
      </div>
    </div>
  );
}
