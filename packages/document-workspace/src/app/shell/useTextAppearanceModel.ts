import { useLayoutEffect, type RefObject } from "react";
import type { LoadedDocument, ViewMode } from "@rightkit/document-core/documents/types";
import { useSettings } from "@rightkit/document-core/settings/settings";
import { useDismiss, useModalDismiss } from "@rightkit/platform-ui/headless";
import {
  READING_WIDTH,
  READING_WIDTH_MODES,
  appearanceSurface,
  readingFonts,
  zoomPercent,
} from "./textAppearanceModel.js";

/** State and handlers for the text-size popover. Keeps the popover's dismiss and focus rules. */
export function useTextAppearanceModel({
  doc,
  view,
  onClose,
  panelRef,
  scrimRef,
}: {
  doc: LoadedDocument;
  view: ViewMode;
  onClose: () => void;
  panelRef: RefObject<HTMLDivElement | null>;
  scrimRef: RefObject<HTMLDivElement | null>;
}) {
  const { settings, update } = useSettings();
  // Escape closes (window capture, stopPropagation only); a click on the scrim closes it.
  const { closing, close } = useModalDismiss(onClose, { escape: true, preventDefault: false });
  useDismiss(() => close(), {
    escape: false,
    outside: "click-target",
    container: panelRef,
    backdrop: scrimRef,
    imeGuard: false,
  });

  // Focus the dialog on open so Escape is scoped to it and screen readers announce it.
  useLayoutEffect(() => {
    panelRef.current?.focus();
  }, []);

  const { sourceSurface, zoomKey, base, min, max } = appearanceSurface(doc, view);
  const current = settings[zoomKey];
  const step = (delta: number) =>
    update({ [zoomKey]: Math.max(min, Math.min(max, current + delta)) });
  const fonts = readingFonts();
  const selectedInList = fonts.some((o) => o.id === settings.fontFamily);

  return {
    closing,
    sourceSurface,
    showWidth: !sourceSurface && doc.format === "md",
    showFont: !sourceSurface,
    zoom: {
      percent: zoomPercent(current, base),
      decreaseDisabled: current <= min,
      increaseDisabled: current >= max,
      resetDisabled: current === base,
      decrease: () => step(-1),
      increase: () => step(1),
      reset: () => update({ [zoomKey]: base }),
    },
    widthModes: READING_WIDTH_MODES.map((mode) => ({
      mode,
      checked: settings.readingWidthMode === mode,
      select: () => update({ readingWidthMode: mode }),
    })),
    columnWidthOpen: settings.readingWidthMode === "column",
    columnWidth: {
      min: READING_WIDTH.min,
      max: READING_WIDTH.max,
      step: READING_WIDTH.step,
      px: settings.readingWidthPx,
      resetDisabled: settings.readingWidthPx === READING_WIDTH.reset,
      setPx: (px: number) => update({ readingWidthPx: px }),
      reset: () => update({ readingWidthPx: READING_WIDTH.reset }),
    },
    fonts: fonts.map((f, index) => {
      const checked = settings.fontFamily === f.id;
      return {
        id: f.id,
        name: f.name,
        stack: f.stack,
        checked,
        tabIndex: checked || (!selectedInList && index === 0) ? 0 : -1,
        select: () => update({ fontFamily: f.id }),
      };
    }),
  };
}
