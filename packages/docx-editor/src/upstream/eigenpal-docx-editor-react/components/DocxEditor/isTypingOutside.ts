/** Whether the caret is in a text field that is not part of the editor. A button or a tab that was
 *  pressed to get here does not count: the editor may take the focus from those. */
export function isTypingOutside(editor: HTMLElement): boolean {
  const active = editor.ownerDocument.activeElement;
  if (!active || editor.contains(active)) return false;
  return (
    active.matches('input, textarea, select, [contenteditable]:not([contenteditable="false"])') ||
    (active as HTMLElement).isContentEditable === true
  );
}
