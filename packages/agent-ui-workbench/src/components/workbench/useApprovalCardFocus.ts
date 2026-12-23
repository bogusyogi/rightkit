import { useEffect, useRef } from "react";

/** A new approval card takes focus when nothing else has it, so its keys work. */
export function useApprovalCardFocus<T extends HTMLElement = HTMLElement>(approvalId: string) {
  const cardRef = useRef<T>(null);
  useEffect(() => {
    void approvalId;
    const card = cardRef.current;
    if (!card) return;
    const active = document.activeElement;
    if (active === null || active === document.body) card.focus();
  }, [approvalId]);
  return cardRef;
}
