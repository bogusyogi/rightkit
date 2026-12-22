// The ⋯ per-message actions dropdown in the reader: useMessageMenu's items with
// their words and icons. Rendered by ReaderMessage while its more-menu is open;
// the published ContextMenu owns dismissal, keyboard navigation and focus restore.
import { ContextMenu, type MenuItem } from "@rightkit/react-shell/react";
import Icon from "../components/Icons.js";
import { useMessageMenu, type MessageMenuItem } from "../models/useMessageMenu.js";
import type { ThreadMessage } from "../lib/ipc.js";

const SNOOZE_WORDS = { hour: "1 hour", tomorrow: "tomorrow", "next-week": "next week" };

function present(item: MessageMenuItem): [icon: string, label: string] {
  const { on, domain } = item;
  switch (item.id) {
    case "reply-all": return ["replyAll", "Reply all"];
    case "unread": return ["mailClosed", "Mark unread"];
    case "spam": return ["spam", "Report spam"];
    case "block": return ["spam", "Block sender"];
    case "filter": return ["archive", "Filter like this (skip Inbox)"];
    case "sender-show": return ["folder", on ? "Stop always showing images" : "Always show images from sender"];
    case "sender-block": return ["spam", on ? "Stop blocking sender images" : "Always block images from sender"];
    case "domain-show": return ["folder", on ? `Stop showing images from ${domain}` : `Always show images from ${domain}`];
    case "domain-block": return ["spam", on ? `Stop blocking images from ${domain}` : `Always block images from ${domain}`];
    case "translate": return ["draft", "Translate message"];
    case "summarize": return ["draft", "Summarize thread (AI)"];
    case "trash": return ["trash", item.permanent ? "Delete forever" : "Delete"];
    case "print": return ["print", "Print"];
    case "original": return ["draft", "Show original"];
    case "eml": return ["folder", "Download .eml"];
    case "important": return ["flag", on ? "Mark not important" : "Mark important"];
    case "tasks": return ["check", "Add to Tasks"];
    case "event": return ["calendar", "Create event"];
    case "snooze": return ["clock", `Snooze · ${SNOOZE_WORDS[item.preset!]}`];
    case "snooze-custom": return ["clock", "Snooze · Pick date/time…"];
    case "unsnooze": return ["clock", "Unsnooze"];
  }
}

export function ReaderMoreMenu({ m, anchor }: { m: ThreadMessage; anchor: Element }) {
  const menu = useMessageMenu(m);
  const items: MenuItem[] = menu.items.map((item) => {
    const [icon, label] = present(item);
    return { id: item.key, icon: <Icon name={icon} size={15} />, label, run: item.run };
  });

  return (
    // Portal events bubble through the React tree; keep them off .msg-head (which collapses the thread).
    <span style={{ display: "contents" }} onClick={(e) => e.stopPropagation()}>
      <ContextMenu
        anchor={anchor}
        placement="bottom-end"
        items={items}
        onClose={menu.close}
        label="Message actions"
        width={260}
      />
    </span>
  );
}
