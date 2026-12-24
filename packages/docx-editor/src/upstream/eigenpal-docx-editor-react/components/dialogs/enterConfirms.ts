import type { KeyboardEvent } from 'react';

/**
 * Whether Enter confirms the dialog. On a button it presses that button, in a text area it starts a
 * new line, and while a word is being composed it ends the composition.
 */
export function enterConfirms(event: KeyboardEvent): boolean {
  if (event.key !== 'Enter' || event.shiftKey || event.nativeEvent.isComposing) return false;
  return !(event.target instanceof Element && event.target.closest('button, textarea'));
}
