// Menu/dialog popover behaviour: dismissal with an exit transition, focus return and arrow-key
// movement through the menu items.
import { useDismiss, useExitTransition, useFocusTrap, useListNavigation } from "@rightkit/platform-ui/headless";
import { useEffect, useLayoutEffect, useRef, useState, type FocusEvent } from "react";

const menuItems = (root: HTMLElement | null) => [
  ...(root?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? []),
];

export function usePopoverModel(onClose: () => void) {
  const panelRef = useRef<HTMLDivElement>(null);
  const backdropRef = useRef<HTMLDivElement>(null);
  const exit = useExitTransition({ exitMs: 80, onClosed: onClose });
  const close = () => void exit.close();
  // Escape and backdrop press dismiss; focus lands on the first item and returns to the opener.
  useDismiss(close, { outside: "click-target", backdrop: backdropRef });
  useFocusTrap(panelRef, true, { autoFocus: false, trap: false });
  const [count, setCount] = useState(0);
  useLayoutEffect(() => {
    const n = menuItems(panelRef.current).length;
    if (n !== count) setCount(n);
  });
  const nav = useListNavigation({
    count,
    role: "menu",
    focusOwner: "list",
    homeEnd: false,
    activateKeys: [],
    keepIndexOnItemsChange: true,
  });
  // biome-ignore lint/correctness/useExhaustiveDependencies: re-run once the items are counted so the first item takes focus on open
  useEffect(() => {
    menuItems(panelRef.current)[nav.activeIndex]?.focus();
  }, [nav.activeIndex, count]);
  const { onKeyDown } = nav.getListProps();
  const onFocus = (event: FocusEvent<HTMLDivElement>) => {
    const at = menuItems(panelRef.current).indexOf(event.target as HTMLElement);
    if (at >= 0) nav.setActiveIndex(at);
  };
  return { panelRef, backdropRef, closing: exit.closing, onKeyDown, onFocus };
}
