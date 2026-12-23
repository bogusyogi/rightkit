/**
 * The source of a recognised block, split into the values its form edits and the Markdown around them.
 *
 * A form is offered only when every value stands in the source word for word with nothing but the
 * block's own syntax between them. A link, bold text, a checkbox or a nested list fails that and the
 * block is edited as source. What the form writes back is the same source with the values replaced,
 * so heading levels, list markers, column alignment and spacing stay as the author wrote them.
 */
import type { RootContent } from "mdast";
import { parseToTree } from "../../parseMarkdown.js";
import {
  buildBlocks,
  type ComparisonData,
  type FaqData,
  type RichTableData,
  type StepperData,
} from "../../semanticBlocks.js";

export interface BlockForm<T> {
  readonly value: T;
  readonly write: (next: T) => string;
}

export interface FaqForm {
  items: { question: string; answer: string }[];
}
export interface StepperForm {
  /** Null when the list has no heading. */
  title: string | null;
  steps: string[];
}
export interface ComparisonForm {
  left: { title: string; items: string[] };
  right: { title: string; items: string[] };
}
export interface TableForm {
  headers: string[];
  rows: string[][];
}

// Each pattern is sticky: it matches only where the previous value ended.
const HEADING = /#{1,6}[ \t]+/y;
const NEXT_HEADING = /[ \t]*\n(?:[ \t]*\n)*#{1,6}[ \t]+/y;
const FIRST_STEP = /[ \t]*\d+[.)][ \t]+/y;
const NEXT_STEP = /[ \t]*\n(?:[ \t]*\n)*[ \t]*\d+[.)][ \t]+/y;
const NEXT_BULLET = /[ \t]*\n(?:[ \t]*\n)*[ \t]*[-+*][ \t]+/y;
const QUESTION = /#{1,6}[ \t]+Q[:.)][ \t]*/iy;
const NEXT_QUESTION = /[ \t]*\n(?:[ \t]*\n)*#{1,6}[ \t]+Q[:.)][ \t]*/iy;
const ANSWER = /[ \t]*\n(?:[ \t]*\n)*/y;
const END = /\s*$/y;
const FIRST_CELL = /[ \t]*\|?[ \t]*/y;
const NEXT_CELL = /[ \t]*\|[ \t]*/y;
const FIRST_ROW = /[ \t]*\|?[ \t]*\n[ \t:|-]+\n[ \t]*\|?[ \t]*/y;
const NEXT_ROW = /[ \t]*\|?[ \t]*\n[ \t]*\|?[ \t]*/y;
const TABLE_END = /[ \t]*\|?\s*$/y;
const EMPTY_TABLE_END = /[ \t]*\|?[ \t]*\n[ \t:|-]+\s*$/y;

/** The source before each value and after the last, or null when anything else stands there. */
function syntaxAround(
  source: string,
  parts: readonly { before: RegExp; value: string }[],
  end: RegExp,
): string[] | null {
  const around: string[] = [];
  let at = 0;
  const take = (pattern: RegExp): boolean => {
    pattern.lastIndex = at;
    const found = pattern.exec(source);
    if (!found) return false;
    around.push(found[0]);
    at += found[0].length;
    return true;
  };
  for (const { before, value } of parts) {
    if (!take(before) || !source.startsWith(value, at)) return null;
    at += value.length;
  }
  return take(end) ? around : null;
}

const fill = (around: readonly string[], values: readonly string[]): string =>
  around.map((syntax, index) => syntax + (values[index] ?? "")).join("");

/** A one-line field cannot show a line break. */
const oneLine = (values: readonly string[]): boolean => values.every((v) => !/[\r\n]/.test(v));

function dataOf<T>(source: string, kind: string): T | null {
  const blocks = buildBlocks(parseToTree(source).children);
  const block = blocks.length === 1 ? blocks[0] : null;
  return block?.kind === "semantic" && block.hit.kind === kind ? (block.hit.data as T) : null;
}

/** Offers the form only when writing it back unchanged gives the same source. */
function checked<T>(source: string, form: BlockForm<T>): BlockForm<T> | null {
  return form.write(form.value) === source ? form : null;
}

function plainText(nodes: readonly RootContent[]): string | null {
  const [node] = nodes;
  if (nodes.length !== 1 || node?.type !== "paragraph") return null;
  const [text] = node.children;
  return node.children.length === 1 && text?.type === "text" && text.value ? text.value : null;
}

export function faqForm(source: string): BlockForm<FaqForm> | null {
  const data = dataOf<FaqData>(source, "faq");
  if (!data) return null;
  const items: FaqForm["items"] = [];
  for (const { question, answer } of data.items) {
    const text = plainText(answer);
    if (text === null) return null;
    items.push({ question, answer: text });
  }
  if (!oneLine(items.map((item) => item.question))) return null;
  const parts = items.flatMap((item, index) => [
    { before: index === 0 ? QUESTION : NEXT_QUESTION, value: item.question },
    { before: ANSWER, value: item.answer },
  ]);
  const around = syntaxAround(source, parts, END);
  if (!around) return null;
  return checked(source, {
    value: { items },
    write: (next) =>
      fill(
        around,
        next.items.flatMap((item) => [item.question, item.answer]),
      ),
  });
}

export function stepperForm(source: string): BlockForm<StepperForm> | null {
  const data = dataOf<StepperData>(source, "stepper");
  if (!data || data.title === "") return null;
  const { title, steps } = data;
  if (!oneLine(title === null ? steps : [title, ...steps])) return null;
  const list = steps.map((value, index) => ({
    before: index === 0 && title === null ? FIRST_STEP : NEXT_STEP,
    value,
  }));
  const parts = title === null ? list : [{ before: HEADING, value: title }, ...list];
  const around = syntaxAround(source, parts, END);
  if (!around) return null;
  const listAround = title === null ? around : around.slice(1);
  return checked(source, {
    value: { title, steps },
    write: (next) => {
      if (title !== null && next.title) return fill(around, [next.title, ...next.steps]);
      const body = fill(listAround, next.steps);
      if (title !== null) return body.replace(/^\s+/, "");
      return next.title ? `# ${next.title}\n\n${body}` : body;
    },
  });
}

export function comparisonForm(source: string): BlockForm<ComparisonForm> | null {
  const data = dataOf<ComparisonData>(source, "comparison");
  if (!data) return null;
  const { left, right } = data;
  const valuesOf = (form: ComparisonForm) => [
    form.left.title,
    ...form.left.items,
    form.right.title,
    ...form.right.items,
  ];
  if (!oneLine(valuesOf(data))) return null;
  const bullets = (items: readonly string[]) =>
    items.map((value) => ({ before: NEXT_BULLET, value }));
  const around = syntaxAround(
    source,
    [
      { before: HEADING, value: left.title },
      ...bullets(left.items),
      { before: NEXT_HEADING, value: right.title },
      ...bullets(right.items),
    ],
    END,
  );
  if (!around) return null;
  return checked(source, {
    value: { left, right },
    write: (next) => fill(around, valuesOf(next)),
  });
}

/** A bar inside a cell is escaped; a trailing backslash must not escape the bar that ends the cell. */
const cellText = (text: string): string =>
  text.replace(/\\?\|/g, "\\|").replace(/[\r\n]+/g, " ").replace(/\\$/, "\\ ");

export function tableForm(source: string): BlockForm<TableForm> | null {
  const data = dataOf<RichTableData>(source, "richTable");
  if (!data) return null;
  const { headers, rows } = data;
  const parts = [
    ...headers.map((value, index) => ({ before: index === 0 ? FIRST_CELL : NEXT_CELL, value })),
    ...rows.flatMap((row, rowIndex) =>
      row.map((value, index) => ({
        before: index > 0 ? NEXT_CELL : rowIndex === 0 ? FIRST_ROW : NEXT_ROW,
        value,
      })),
    ),
  ];
  const around = syntaxAround(source, parts, rows.length > 0 ? TABLE_END : EMPTY_TABLE_END);
  if (!around) return null;
  return checked(source, {
    value: { headers, rows },
    write: (next) => fill(around, [...next.headers, ...next.rows.flat()].map(cellText)),
  });
}
