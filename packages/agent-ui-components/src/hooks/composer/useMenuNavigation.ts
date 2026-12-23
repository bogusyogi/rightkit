import { useCallback, useEffect, useState, type KeyboardEvent, type RefObject } from "react";

/**
 * Keyboard navigation across the enabled menu items of a menu and its flyout. `focusEdge` focuses the
 * first or last item once the menu is open.
 */
export function useMenuNavigation(
  open: boolean,
  menuRef: RefObject<HTMLElement | null>,
  flyoutRef: RefObject<HTMLElement | null>,
) {
  const [initialFocus, focusEdge] = useState<"first" | "last" | null>(null);

  const menuItems = useCallback(
    () =>
      [menuRef, flyoutRef].flatMap((ref) =>
        Array.from(
          ref.current?.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]:not(:disabled)') ?? [],
        ),
      ),
    [menuRef, flyoutRef],
  );

  const onMenuKeyDown = (event: KeyboardEvent) => {
    const items = menuItems();
    const current = items.indexOf(event.target as HTMLButtonElement);
    if (current < 0) return;
    const focusAt = (index: number) => items[(index + items.length) % items.length]?.focus();
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      event.preventDefault();
      focusAt(current + 1);
    } else if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      event.preventDefault();
      focusAt(current - 1);
    } else if (event.key === "Home") {
      event.preventDefault();
      items[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      items.at(-1)?.focus();
    }
  };

  useEffect(() => {
    if (!open || !initialFocus) return;
    const items = menuItems();
    items[initialFocus === "first" ? 0 : items.length - 1]?.focus();
    focusEdge(null);
  }, [initialFocus, menuItems, open]);

  return { onMenuKeyDown, focusEdge };
}
