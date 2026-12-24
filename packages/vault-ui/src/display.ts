/**
 * How a vault window shows names, ids, codes and sizes, and how a record type's fields are asked for. Names and labels
 * come from the app; nothing here holds copy or a secret.
 */
import { identifierWords, kindLabel } from "./items.js";
import type { TemplateFieldKind } from "./templates.js";
import type { Collection, ItemSummary } from "./vault.js";

/** A field's label: the app's word for it, otherwise its name as words with a capital first letter. */
export const fieldLabel = (name: string, labels: Readonly<Record<string, string | undefined>>): string =>
  labels[name] ?? identifierWords(name).replace(/^./, (c) => c.toUpperCase());

/** A record type's name: the app's word for it, otherwise its id as words. */
export const templateName = (id: string, names: Readonly<Record<string, string | undefined>>): string => names[id] ?? identifierWords(id);

/**
 * The record types a form offers. "None" is offered only while none is chosen (an empty id), and a chosen id the engine
 * no longer lists stays selectable under its own words.
 */
export function recordTypeOptions(
  templates: readonly { id: string }[],
  templateId: string | undefined,
  names: Readonly<Record<string, string | undefined>>,
  noneLabel: string,
): { value: string; label: string }[] {
  return [
    ...(templateId === "" ? [{ value: "", label: noneLabel }] : []),
    ...templates.map((t) => ({ value: t.id, label: templateName(t.id, names) })),
    ...(templateId && !templates.some((t) => t.id === templateId) ? [{ value: templateId, label: identifierWords(templateId) }] : []),
  ];
}

const INPUT_TYPES: Partial<Record<TemplateFieldKind, string>> = { date: "date", month: "month", url: "url", email: "email", phone: "tel" };

/** The `type` of the one-line input for a plain field. A `multiline` field takes a text area instead. */
export const fieldInputType = (kind: TemplateFieldKind): string => INPUT_TYPES[kind] ?? "text";

/** The keyboard a one-line input asks for. */
export const fieldInputMode = (kind: TemplateFieldKind): "numeric" | undefined => (kind === "number" ? "numeric" : undefined);

/** A collection's name, or its id when the list does not hold it. */
export const collectionName = (collections: readonly Pick<Collection, "id" | "name">[], id: string): string =>
  collections.find((c) => c.id === id)?.name ?? id;

/** The second line of an item in a list: its user name, otherwise the name of its kind. */
export const itemSubtitle = (item: Pick<ItemSummary, "username" | "kind">, kindNames: Readonly<Record<string, string | undefined>>): string =>
  item.username ?? kindLabel(item.kind, kindNames);

/** The first eight characters of a long id, marked as cut. */
export const shortId = (id: string): string => `${id.slice(0, 8)}…`;

/** A code with its characters apart, so a screen reader says each one. */
export const spacedCode = (code: string): string => code.split("").join(" ");

/** An attachment's size in whole KB, rounded up; an empty file still counts as 1. */
export const attachmentSizeKb = (bytes: number): number => Math.max(1, Math.ceil(bytes / 1024));
