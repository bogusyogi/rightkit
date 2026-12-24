// The date and time being typed into a snooze picker, for the list's selection.
import { useState } from "react";
import { useAppStore } from "../store/index.js";

/** `snooze` is the toolbar model's; a value that cannot be used is shown as the app's error. */
export function useSnoozeDraft(snooze: {
  submitPicker(value: string, report: (message: string) => void): void;
  closePicker(): void;
}) {
  const [value, setValue] = useState("");
  const setErr = useAppStore((s) => s.setErr);
  return { value, setValue, submit: () => snooze.submitPicker(value, setErr), cancel: snooze.closePicker };
}
