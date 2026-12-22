import { useCallback, useState, type CSSProperties, type FocusEvent } from "react";

/**
 * Keyboard focus ring for image controls that have no focus style of their own (for example the
 * colour swatch, whose native colour input is hidden under its visual). The ring shows only for
 * keyboard focus: `:focus-visible` is asked of the element, so a mouse click draws no ring.
 */
export function useFocusRing() {
  const [ringed, setRinged] = useState(false);
  const onFocus = useCallback((event: FocusEvent<HTMLElement>) => {
    setRinged(event.currentTarget.matches(":focus-visible"));
  }, []);
  const onBlur = useCallback(() => setRinged(false), []);
  const style: CSSProperties | undefined = ringed
    ? { outline: "2px solid var(--_rkiv-input-focus)", outlineOffset: 2 }
    : undefined;
  return { ringed, style, onFocus, onBlur };
}
