import { useState } from "react";

/** Holds a switch locked while the change it asked for is in flight. */
export function usePendingSwitch<T>(change: (value: T) => Promise<unknown>) {
  const [pending, setPending] = useState(false);

  async function switchTo(value: T) {
    setPending(true);
    try {
      await change(value);
    } finally {
      setPending(false);
    }
  }

  return { pending, switchTo };
}
