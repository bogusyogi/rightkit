// A recipient field as chips plus a draft. The value stays one comma-joined string; this is a
// view of it.
import { useRef, type KeyboardEvent } from "react";

function parseTokens(raw: string): string[] {
  return raw
    .split(/[,;]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export function splitRecipients(raw: string): { chips: string[]; draft: string } {
  if (!raw.trim()) return { chips: [], draft: "" };
  if (/[,;]\s*$/.test(raw)) return { chips: parseTokens(raw), draft: "" };
  const parts = raw.split(/[,;]/);
  return {
    chips: parts.slice(0, -1).map((s) => s.trim()).filter(Boolean),
    draft: (parts[parts.length - 1] ?? "").trimStart(),
  };
}

function joinCommitted(chips: string[]): string {
  return chips.length ? `${chips.join(", ")}, ` : "";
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
    if (!next) return;
    onChange(joinCommitted([...chips, next]));
  }

  function handleKey(e: KeyboardEvent<HTMLInputElement>) {
    if ((e.key === "," || e.key === ";") && draft.trim()) {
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
        onChange(
          chips
            .filter((_, j) => j !== i)
            .join(", ") + (chips.length > 1 ? ", " : "")
        );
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
        if (v.endsWith(",") || v.endsWith(";")) {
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
