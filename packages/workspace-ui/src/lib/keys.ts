/** The parts of a key event a field's submit rule reads; a React keyboard event satisfies it. */
export interface SubmitKeyEvent {
  key: string;
  nativeEvent: { isComposing?: boolean; keyCode?: number };
}

/** Whether a key press submits a one-line field: Enter, unless it only ends an input-method composition. */
export function isSubmitKey(event: SubmitKeyEvent): boolean {
  return event.key === "Enter" && !event.nativeEvent.isComposing && event.nativeEvent.keyCode !== 229;
}
