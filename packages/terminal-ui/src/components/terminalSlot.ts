import { type RefObject, useEffect, useRef, useState } from "react";

let activeSlot: HTMLElement | null = null;
const slotListeners = new Set<() => void>();

function publishSlot(slot: HTMLElement | null): void {
  activeSlot = slot;
  for (const listener of slotListeners) listener();
}

function subscribeSlot(listener: () => void): () => void {
  slotListeners.add(listener);
  return () => slotListeners.delete(listener);
}

export function useTerminalSlotRef(): RefObject<HTMLDivElement | null> {
  const ref = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    publishSlot(element);
    return () => {
      if (activeSlot === element) publishSlot(null);
    };
  }, []);
  return ref;
}

export function useTerminalSlot(): HTMLElement | null {
  const [slot, setSlot] = useState(activeSlot);
  useEffect(() => {
    const unsubscribe = subscribeSlot(() => setSlot(activeSlot));
    setSlot(activeSlot);
    return unsubscribe;
  }, []);
  return slot;
}
