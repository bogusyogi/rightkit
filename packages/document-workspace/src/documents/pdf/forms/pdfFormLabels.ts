import type { PDFDocumentProxy } from "pdfjs-dist";
import type { PdfFormField } from "./pdfFormsBridge.js";

// Many forms, the tax ones among them, name their fields only in code ("f1_01[0]"). The person
// reads the words printed beside the box, so those become the name here too.

interface Run {
  text: string;
  left: number;
  right: number;
  baseline: number;
}

const MAX_LABEL = 80;

/** The words of a page, joined into phrases that sit on one line. */
async function phrases(pdf: PDFDocumentProxy, pageNumber: number): Promise<Run[]> {
  const page = await pdf.getPage(pageNumber);
  const { items } = await page.getTextContent();
  const runs: Run[] = [];
  for (const item of items) {
    if (!("str" in item) || !/[\p{L}\p{N}]/u.test(item.str)) continue;
    const left = Number(item.transform[4]);
    const baseline = Number(item.transform[5]);
    const last = runs.at(-1);
    if (last && Math.abs(last.baseline - baseline) < 2 && left >= last.left && left - last.right < 8) {
      last.text += (left - last.right > 1 ? " " : "") + item.str;
      last.right = left + item.width;
    } else {
      runs.push({ text: item.str, left, right: left + item.width, baseline });
    }
  }
  return runs;
}

/** A label that wraps: the lines above `run` that start where it does, joined to it. */
function wholeText(run: Run, runs: readonly Run[]): string {
  let { text, baseline } = run;
  for (let lines = 0; lines < 4; lines++) {
    if (/^\d+[a-z]?\s/.test(text)) break;
    const line = runs.find(
      (other) =>
        other.baseline > baseline + 4 &&
        other.baseline < baseline + 11 &&
        other.left <= run.left + 2 &&
        run.left - other.left < 20,
    );
    if (!line) break;
    text = `${line.text} ${text}`;
    baseline = line.baseline;
  }
  return text;
}

function nearest(runs: readonly Run[], distance: (run: Run) => number | null): string | null {
  let best: { run: Run; distance: number } | null = null;
  for (const run of runs) {
    const value = distance(run);
    if (value !== null && (best === null || value < best.distance)) {
      best = { run, distance: value };
    }
  }
  const text = (best ? wholeText(best.run, runs) : "")
    .replace(/(\s*\.){3,}/g, " ").replace(/\s+/g, " ").trim();
  if (!text) return null;
  return text.length > MAX_LABEL ? `${text.slice(0, MAX_LABEL).trimEnd()}…` : text;
}

function printedLabel(field: PdfFormField, runs: readonly Run[]): string | null {
  const place = field.widgets[0];
  if (!place) return null;
  const [left, bottom, right, top] = place.rect;
  const sameLine = (run: Run) => run.baseline > bottom - 4 && run.baseline < top;
  const before = (reach: number) => (run: Run) =>
    sameLine(run) && run.right <= left + 3 && left - run.right < reach ? left - run.right : null;
  if (field.kind === "checkbox" || field.kind === "radio") {
    const after = (run: Run) =>
      sameLine(run) && run.left >= right - 2 && run.left - right < 16 ? run.left - right : null;
    return nearest(runs, after) ?? nearest(runs, before(200));
  }
  const above = (run: Run) =>
    run.left < right && run.right > left && run.baseline > (bottom + top) / 2 && run.baseline < top + 24
      ? Math.abs(run.baseline - top)
      : null;
  return nearest(runs.filter((run) => run.text.length <= 60), before(24)) ?? nearest(runs, above) ?? nearest(runs, before(200));
}

/** Gives every field a name a person can read: its own, the printed words beside it, or its place. */
export async function labelFormFields(
  fields: readonly PdfFormField[],
  pdf: PDFDocumentProxy,
): Promise<PdfFormField[]> {
  const pages = new Map<number, Promise<Run[]>>();
  const seen = new Map<string, number>();
  const perPage = new Map<number, number>();
  const labelled: PdfFormField[] = [];
  for (const field of fields) {
    const page = field.widgets[0]?.page;
    const place = (perPage.get(page ?? 0) ?? 0) + 1;
    perPage.set(page ?? 0, place);
    let label = field.label;
    if (!label && page !== undefined) {
      const runs = pages.get(page) ?? phrases(pdf, page).catch(() => []);
      pages.set(page, runs);
      label = printedLabel(field, await runs);
    }
    label ??= page === undefined ? `Field ${place}` : `Page ${page}, field ${place}`;
    const times = (seen.get(label) ?? 0) + 1;
    seen.set(label, times);
    labelled.push({ ...field, label: times === 1 ? label : `${label} (${times})` });
  }
  return labelled;
}
