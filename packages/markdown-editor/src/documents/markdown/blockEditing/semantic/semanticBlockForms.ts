/**
 * The source of a recognised block, split into the values its form edits and the Markdown around them.
 *
 * A form is offered only when every value stands in the source word for word with nothing but the
 * block's own syntax between them. A link, bold text, a checkbox or a nested list fails that and the
 * block is edited as source. What the form writes back is the same source with the values replaced,
 * so heading levels, list markers, column alignment and spacing stay as the author wrote them.
 */
import type { RootContent } from "mdast";
import { escapeTableCell } from "../../editors/tableModel.js";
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
// Every row has its outer bars: without them an emptied first or last cell would be no cell.
const NEXT_CELL = /[ \t]*\|[ \t]*/y;
const FIRST_ROW = /[ \t]*\|[ \t]*\n[ \t:|-]+\n[ \t]*\|[ \t]*/y;
const NEXT_ROW = /[ \t]*\|[ \t]*\n[ \t]*\|[ \t]*/y;
const TABLE_END = /[ \t]*\|\s*$/y;

/** Characters the parser sets for plain typing, and what stands in the source for them. */
const TYPED: Readonly<Record<string, readonly string[]>> = {
  "\u2018": ["'"],
  "\u2019": ["'"],
  "\u201c": ['"'],
  "\u201d": ['"'],
  "\u2013": ["--"],
  "\u2014": ["---", "--"],
  "\u2026": ["..."],
};

/** Where `value` ends when it stands at `at`, or null. */
function endOfValue(source: string, at: number, value: string): number | null {
  let end = at;
  for (const character of value) {
    const typed = [character, ...(TYPED[character] ?? [])].find((s) => source.startsWith(s, end));
    if (typed === undefined) return null;
    end += typed.length;
  }
  return end;
}

/**
 * The values as the source has them, with the source before each one and after the last. Null when
 * anything but the block's syntax stands there.
 */
function syntaxAround(
  source: string,
  parts: readonly { before: RegExp; value: string }[],
  end: RegExp,
): { around: string[]; values: string[] } | null {
  const around: string[] = [];
  const values: string[] = [];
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
    const valueEnd = take(before) ? endOfValue(source, at, value) : null;
    if (valueEnd === null) return null;
    values.push(source.slice(at, valueEnd));
    at = valueEnd;
  }
  return take(end) ? { around, values } : null;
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
  const parts: { before: RegExp; value: string }[] = [];
  for (const { question, answer } of data.items) {
    const text = plainText(answer);
    if (text === null || !oneLine([question])) return null;
    parts.push({ before: parts.length === 0 ? QUESTION : NEXT_QUESTION, value: question });
    parts.push({ before: ANSWER, value: text });
  }
  const found = syntaxAround(source, parts, END);
  if (!found) return null;
  const { around, values } = found;
  return checked(source, {
    value: {
      items: data.items.map((_, index) => ({
        question: values[index * 2],
        answer: values[index * 2 + 1],
      })),
    },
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
  const list = data.steps.map((value, index) => ({
    before: index === 0 && data.title === null ? FIRST_STEP : NEXT_STEP,
    value,
  }));
  const parts = data.title === null ? list : [{ before: HEADING, value: data.title }, ...list];
  const found = syntaxAround(source, parts, END);
  if (!found || !oneLine(found.values)) return null;
  const { around, values } = found;
  const title = data.title === null ? null : values[0];
  const steps = title === null ? values : values.slice(1);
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
  const bullets = (items: readonly string[]) =>
    items.map((value) => ({ before: NEXT_BULLET, value }));
  const found = syntaxAround(
    source,
    [
      { before: HEADING, value: left.title },
      ...bullets(left.items),
      { before: NEXT_HEADING, value: right.title },
      ...bullets(right.items),
    ],
    END,
  );
  if (!found || !oneLine(found.values)) return null;
  const { around, values } = found;
  const rightAt = 1 + left.items.length;
  return checked(source, {
    value: {
      left: { title: values[0], items: values.slice(1, rightAt) },
      right: { title: values[rightAt], items: values.slice(rightAt + 1) },
    },
    write: (next) => fill(around, valuesOf(next)),
  });
}

export function tableForm(source: string): BlockForm<TableForm> | null {
  const data = dataOf<RichTableData>(source, "richTable");
  if (!data) return null;
  const lines = [data.headers, ...data.rows];
  const parts = lines.flatMap((row, line) =>
    row.map((value, index) => ({
      before: index > 0 || line === 0 ? NEXT_CELL : line === 1 ? FIRST_ROW : NEXT_ROW,
      value,
    })),
  );
  const found = syntaxAround(source, parts, TABLE_END);
  if (!found) return null;
  const { around, values } = found;
  let at = 0;
  const [headers, ...rows] = lines.map((row) => {
    at += row.length;
    return values.slice(at - row.length, at);
  });
  return checked(source, {
    value: { headers, rows },
    write: (next) => fill(around, [...next.headers, ...next.rows.flat()].map(escapeTableCell)),
  });
}
