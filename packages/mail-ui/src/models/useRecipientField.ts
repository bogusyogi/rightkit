// A recipient field as chips plus a draft. The value stays one comma-joined string; this is a
// view of it.
import { useRef, type KeyboardEvent } from "react";
import { entryIsClosed, splitRecipientList } from "../lib/composeSession.js";

export function splitRecipients(raw: string): { chips: string[]; draft: string } {
  if (!raw.trim()) return { chips: [], draft: "" };
  const parts = splitRecipientList(raw);
  const draft = (parts.pop() ?? "").trimStart();
  return { chips: parts.map((s) => s.trim()).filter(Boolean), draft };
}

function joinCommitted(chips: string[]): string {
  return chips.length ? `${chips.join(", ")}, ` : "";
}

/** The field without chip `index`; what is being typed stays. */
export function withoutChip(raw: string, index: number): string {
  const { chips, draft } = splitRecipients(raw);
  return joinCommitted(chips.filter((_, i) => i !== index)) + draft;
}

export interface RecipientFieldOptions {
  value: string;
  onChange: (joined: string) => void;
  onKeyDown?: (e: KeyboardEvent<HTMLInputElement>) => void;
  onBlur?: () => void;
}

export function useRecipientField({ value, onChange, onKeyDown, onBlur }: RecipientFieldOptions) {
  const { chips, draft } = splitRecipients(value);
  const inputRef = useRef<HTMLInputElement>(null);

  function commit(raw: string) {
    const next = raw.trim();
    if (!next || !entryIsClosed(next)) return;
    onChange(joinCommitted([...chips, next]));
  }

  function handleKey(e: KeyboardEvent<HTMLInputElement>) {
    // Inside a quoted name the separator is typed text.
    const ends = entryIsClosed(draft) && entryIsClosed(draft.slice(0, e.currentTarget.selectionStart ?? draft.length));
    if ((e.key === "," || e.key === ";") && draft.trim() && ends) {
      e.preventDefault();
      commit(draft);
      return;
    }
    if (e.key === "Backspace" && !draft && chips.length > 0) {
      e.preventDefault();
      onChange(joinCommitted(chips.slice(0, -1)));
    }
    onKeyDown?.(e);
    if (e.key === "Enter" && draft.trim() && !e.defaultPrevented) {
      e.preventDefault();
      commit(draft);
    }
  }

  return {
    chips: chips.map((address, i) => ({
      key: `${address}-${i}`,
      address,
      /** Wire to mouse down: it prevents the default so the input does not blur first. */
      remove(event?: { preventDefault(): void }) {
        event?.preventDefault();
        onChange(withoutChip(value, i));
      },
    })),
    /** For the element around the field: a click anywhere in it puts the caret in the input. */
    focus: () => inputRef.current?.focus(),
    /** Spread on the text input. */
    inputProps: {
      ref: inputRef,
      value: draft,
      onChange: (e: { target: { value: string } }) => {
        const v = e.target.value;
        if (/[,;]$/.test(v) && splitRecipientList(v).pop() === "") {
          commit(v.slice(0, -1));
          return;
        }
        onChange([...chips, v].join(", "));
      },
      onKeyDown: handleKey,
      onBlur: () => {
        commit(draft);
        onBlur?.();
      },
    },
  };
}
