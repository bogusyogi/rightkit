// Turns the current text selection into underline or strikeout commands. Screen rectangles of the
// selected text are converted to PDF user space with the page's own viewport, so rotated pages
// get the same quads the composer expects. The commands are queued through the existing edit
// session, so they save, undo and redo like every other source edit.

import type { PageViewport } from "pdfjs-dist";
import {
  markupCommandProblem,
  PDF_MARKUP_MAX_QUADS,
  type PdfAddMarkup,
  type PdfColor,
  type PdfEditCommand,
  type PdfMarkupKind,
} from "../pdfEditModel.js";

/** Pen colour for new markup: black, so it prints the same on every theme. */
export const DEFAULT_MARKUP_COLOR: PdfColor = { r: 0, g: 0, b: 0, alpha: 1 };

export interface ScreenRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** The part of a page viewport this module uses; a real pdf.js PageViewport satisfies it. */
export type MarkupViewport = Pick<PageViewport, "convertToPdfPoint" | "convertToViewportPoint">;

/**
 * Converts screen rectangles on one page to flat PDF-space quads (eight numbers each, corners in
 * top-left, top-right, bottom-left, bottom-right order). Rectangles with no area are skipped.
 * `origin` is the page slot's screen position; the viewport maps page-local pixels to PDF space,
 * so rotation is handled by pdf.js itself.
 */
export function screenRectsToQuads(
  rects: readonly ScreenRect[],
  origin: { left: number; top: number },
  viewport: MarkupViewport,
): number[] {
  const quads: number[] = [];
  for (const rect of rects) {
    if (!(rect.right > rect.left && rect.bottom > rect.top)) continue;
    const corners: [number, number][] = [
      [rect.left, rect.top],
      [rect.right, rect.top],
      [rect.left, rect.bottom],
      [rect.right, rect.bottom],
    ];
    for (const [x, y] of corners) {
      const point = viewport.convertToPdfPoint(x - origin.left, y - origin.top);
      quads.push(point[0] ?? Number.NaN, point[1] ?? Number.NaN);
    }
  }
  return quads;
}

/** Screen rectangles of the selection, grouped by page slot (`data-page`). */
export interface SelectedPageRects {
  page: number;
  origin: { left: number; top: number };
  rects: ScreenRect[];
}

/**
 * Reads the browser selection and groups its client rectangles by the page slot each one sits in.
 * `slots` are the viewer's `[data-page]` elements. Text outside every slot is ignored.
 */
export function selectedRectsByPage(
  selection: Selection,
  slots: readonly HTMLElement[],
): SelectedPageRects[] {
  const byPage = new Map<number, SelectedPageRects>();
  for (let index = 0; index < selection.rangeCount; index += 1) {
    const range = selection.getRangeAt(index);
    for (const rect of Array.from(range.getClientRects())) {
      const centreX = (rect.left + rect.right) / 2;
      const centreY = (rect.top + rect.bottom) / 2;
      for (const slot of slots) {
        const box = slot.getBoundingClientRect();
        if (centreX < box.left || centreX > box.right || centreY < box.top || centreY > box.bottom) {
          continue;
        }
        const page = Number(slot.dataset.page);
        if (!Number.isInteger(page) || page < 1) break;
        let group = byPage.get(page);
        if (!group) {
          group = { page, origin: { left: box.left, top: box.top }, rects: [] };
          byPage.set(page, group);
        }
        group.rects.push({ left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom });
        break;
      }
    }
  }
  return [...byPage.values()].sort((a, b) => a.page - b.page);
}

export interface MarkupBuildResult {
  commands: PdfAddMarkup[];
  /** Plain-English reason nothing was built, or null. */
  problem: string | null;
}

/**
 * Builds one command per page that has selected text. `viewports` maps page number to its current
 * viewport; a page without one is reported rather than skipped silently.
 */
export function buildSelectionMarkups(options: {
  selection: Selection;
  slots: readonly HTMLElement[];
  viewports: ReadonlyMap<number, MarkupViewport>;
  markup: PdfMarkupKind;
  color?: PdfColor;
  makeId: (page: number) => string;
}): MarkupBuildResult {
  const groups = selectedRectsByPage(options.selection, options.slots);
  if (groups.length === 0) {
    return { commands: [], problem: "Select some text first, then choose underline or strikeout." };
  }
  const commands: PdfAddMarkup[] = [];
  for (const group of groups) {
    const viewport = options.viewports.get(group.page);
    if (!viewport) {
      return {
        commands: [],
        problem: `Page ${group.page} is not ready yet. Wait for it to draw, then try again.`,
      };
    }
    const quads = screenRectsToQuads(group.rects, group.origin, viewport);
    if (quads.length === 0) continue;
    if (quads.length / 8 > PDF_MARKUP_MAX_QUADS) {
      return {
        commands: [],
        problem: "This selection spans too many lines to mark at once. Mark it in smaller parts.",
      };
    }
    const command: PdfAddMarkup = {
      kind: "addMarkup",
      id: options.makeId(group.page),
      page: group.page,
      markup: options.markup,
      quads,
      color: options.color ?? DEFAULT_MARKUP_COLOR,
    };
    const problem = markupCommandProblem(command);
    if (problem !== null) return { commands: [], problem };
    commands.push(command);
  }
  if (commands.length === 0) {
    return { commands, problem: "The selected text has no visible area to mark." };
  }
  return { commands, problem: null };
}

/**
 * Queues the commands through the existing session: each is applied to the session's source
 * commands, then registered on the shared undo history so Undo reverts it in order.
 */
export function queueMarkupCommands(
  commands: readonly PdfAddMarkup[],
  session: { apply: (command: PdfEditCommand) => void },
  registerCommitted: (command: PdfEditCommand) => void,
): void {
  for (const command of commands) {
    session.apply(command);
    registerCommitted(command);
  }
}

/** Stroke width of pending markup lines, in viewport pixels. */
const OVERLAY_LINE_PX = 1.5;

/** One line to draw for a pending markup, in viewport pixels. */
export interface MarkupLine {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  width: number;
}

/**
 * Lines the overlay draws before save, using the same geometry the composer writes: underline
 * along the bottom of each quad, strikeout through its middle. Non-finite output is dropped.
 */
export function markupOverlayLines(command: PdfAddMarkup, viewport: MarkupViewport): MarkupLine[] {
  const lines: MarkupLine[] = [];
  for (let offset = 0; offset + 8 <= command.quads.length; offset += 8) {
    const xs = [0, 2, 4, 6].map((i) => command.quads[offset + i] ?? Number.NaN);
    const ys = [1, 3, 5, 7].map((i) => command.quads[offset + i] ?? Number.NaN);
    const minX = Math.min(...xs);
    const maxX = Math.max(...xs);
    const minY = Math.min(...ys);
    const maxY = Math.max(...ys);
    const height = maxY - minY;
    const thickness = Math.max(0.5, height * 0.07);
    const y = command.markup === "underline" ? minY + thickness : (minY + maxY) / 2;
    const start = viewport.convertToViewportPoint(minX, y);
    const end = viewport.convertToViewportPoint(maxX, y);
    const x1 = start[0] ?? Number.NaN;
    const y1 = start[1] ?? Number.NaN;
    const x2 = end[0] ?? Number.NaN;
    const y2 = end[1] ?? Number.NaN;
    if ([x1, y1, x2, y2].every((value) => Number.isFinite(value))) {
      lines.push({ x1, y1, x2, y2, width: OVERLAY_LINE_PX });
    }
  }
  return lines;
}
