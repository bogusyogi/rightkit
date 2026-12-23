// Which item's menu is open, and the element it hangs from. One menu is open at a time.
import { useState } from "react";

export function useOpenMenu(): {
  /** The id of the item whose menu is open, or null. */
  openId: string | null;
  /** The element the open menu hangs from, or null. */
  anchor: Element | null;
  /** Opens the menu of `id` from `anchor`. */
  open: (id: string, anchor: Element) => void;
  /** Opens the menu of `id` from `anchor`, or closes it when `id`'s menu is already open. */
  toggle: (id: string, anchor: Element) => void;
  close: () => void;
} {
  const [openId, setOpenId] = useState<string | null>(null);
  const [anchor, setAnchor] = useState<Element | null>(null);
  return {
    openId,
    anchor,
    open: (id, el) => {
      setAnchor(el);
      setOpenId(id);
    },
    toggle: (id, el) => {
      if (openId === id) setOpenId(null);
      else {
        setAnchor(el);
        setOpenId(id);
      }
    },
    close: () => setOpenId(null),
  };
}
