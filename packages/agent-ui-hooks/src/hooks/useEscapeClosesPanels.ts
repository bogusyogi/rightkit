import { useEffect } from "react";

/** Escape closes an open panel first, then the terminal; the event is consumed when it acts. */
export function useEscapeClosesPanels({
  activePanel,
  otherPanelOpen,
  terminalOpen,
  onClosePanel,
  onToggleTerminal,
}: {
  activePanel: unknown;
  otherPanelOpen: boolean;
  terminalOpen: boolean;
  onClosePanel: () => void;
  onToggleTerminal: () => void;
}) {
  useEffect(() => {
    if (!activePanel && !otherPanelOpen && !terminalOpen) return;
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      if (activePanel || otherPanelOpen) onClosePanel();
      else onToggleTerminal();
    };
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [activePanel, otherPanelOpen, terminalOpen, onClosePanel, onToggleTerminal]);
}
