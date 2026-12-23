import { useEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

/**
 * Render children into the title bar's slot.
 *
 * A session header is built where its handlers and session state live, but it
 * belongs in the window bar. A portal moves the rendered output there without
 * threading its props up the tree.
 *
 * The host's title bar owns the slot, an element with `data-cr-titlebar-slot`
 * mounted earlier in the tree. Without one this renders nothing.
 */
export default function TitleBarSlotPortal({ children }: { children: ReactNode }) {
  const [slot, setSlot] = useState<Element | null>(null);

  useEffect(() => {
    setSlot(document.querySelector("[data-cr-titlebar-slot]"));
  }, []);

  if (!slot) return null;
  return createPortal(children, slot);
}
