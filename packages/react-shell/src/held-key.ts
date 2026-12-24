/**
 * `onKeyDown` for a button that asks "click again to confirm": a held Enter clicks a button again and again, so it
 * would answer its own question. The repeats are refused; the first press and other keys pass.
 */
export function ignoreHeldEnter(event: { repeat: boolean; key: string; preventDefault: () => void }): void {
  if (event.repeat && event.key === "Enter") event.preventDefault();
}
