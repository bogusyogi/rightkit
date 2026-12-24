import { useState } from "react";

/**
 * Ask before acting: the item asked about is held until the person confirms or cancels. `confirm`
 * closes the question and acts on the item; with nothing asked it does nothing.
 */
export function usePendingConfirm<T>(act: (item: T) => unknown) {
  const [pending, setPending] = useState<T | null>(null);
  const cancel = () => setPending(null);
  const confirm = () => {
    setPending(null);
    if (pending !== null) act(pending);
  };
  return { pending, ask: (item: T) => setPending(() => item), cancel, confirm };
}
