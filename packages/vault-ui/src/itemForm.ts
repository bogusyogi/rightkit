/**
 * The model of an item form: which rows and secrets a record type shows, and the checked save. The engine decides what a
 * record type holds; this arranges it for editing and sends it in the right order. No wording lives here.
 */
import { EngineError } from "./engine.js";
import { buildItemEdit, type ItemEditError, type ItemEditFormInput } from "./itemEdit.js";
import type { ViewGuard } from "./records.js";
import type { RecordTemplate, TemplateClient, TemplateField } from "./templates.js";
import type { ItemKind, ItemSummary, VaultClient } from "./vault.js";

export interface FieldRow {
  key: number;
  name: string;
  value: string;
}

/** Plain fields the engine writes itself, across every record type it knows. */
export const managedNames = (list: readonly RecordTemplate[]): Set<string> => new Set(list.flatMap((t) => t.managed_fields));

/** The record type an item follows when it names none: its kind's own, or the login type for a new item. */
export function defaultTemplateId(list: readonly RecordTemplate[], item?: { kind: ItemKind }): string {
  if (item) return list.find((t) => t.kind === item.kind)?.id ?? "";
  return list.find((t) => t.kind === "login")?.id ?? list[0]?.id ?? "";
}

const nextKey = (rows: readonly FieldRow[]): number => Math.max(-1, ...rows.map((r) => r.key)) + 1;

/**
 * The rows for a record type's plain fields come first, one per field, even when empty. Rows that are not part of the
 * type stay after them when they hold something or have no name yet: an empty named one is a box of the type before.
 */
export function withTemplateRows(rows: readonly FieldRow[], fields: readonly TemplateField[]): FieldRow[] {
  let key = nextKey(rows);
  const plain = fields.filter((f) => !f.secret).map((f) => f.name);
  const fixed = plain.map((name) => rows.find((r) => r.name === name) ?? { key: key++, name, value: "" });
  return [...fixed, ...rows.filter((r) => !plain.includes(r.name) && (r.value !== "" || r.name === ""))];
}

/** What a form becomes once the record types are read: the type it follows, and its rows without the managed ones. */
export function loadedForm(list: readonly RecordTemplate[], templateId: string | undefined, item: { kind: ItemKind } | undefined, rows: readonly FieldRow[]) {
  const id = templateId ?? defaultTemplateId(list, item);
  const picked = list.find((t) => t.id === id);
  const managed = managedNames(list);
  const kept = rows.filter((r) => !managed.has(r.name));
  return { templateId: id, rows: picked ? withTemplateRows(kept, picked.fields) : kept };
}

/** The plain fields and secrets a form shows for a record type and a stored item. */
export function itemFormShape(
  template: RecordTemplate | undefined,
  item: { secret_fields: readonly string[]; hidden_fields: readonly string[] } | undefined,
  extraSecrets: readonly string[],
) {
  const fields = template?.fields ?? [];
  const secrets = fields.filter((f) => f.secret);
  const plain = fields.filter((f) => !f.secret);
  // Secrets the engine marks hidden (files, recovery codes, one-time seeds) have their own blocks; a record type that
  // names one still lists it here, so it can be replaced or removed.
  const storedSecrets = item?.secret_fields ?? [];
  const hidden = new Set(item?.hidden_fields ?? []);
  const required = new Set(secrets.filter((f) => f.required).map((f) => f.name));
  return {
    plainFields: plain,
    plainNames: new Set(plain.map((f) => f.name)),
    storedSecrets,
    secretNames: [...new Set([...secrets.map((f) => f.name), ...storedSecrets.filter((n) => !hidden.has(n)), ...extraSecrets])],
    isRequiredSecret: (name: string): boolean => required.has(name),
    isGeneratable: (name: string): boolean => secrets.find((f) => f.name === name)?.generate ?? false,
  };
}

/** A typed secret name as it is stored: lower case, spaces as underscores. Empty when nothing was typed. */
export const secretFieldName = (typed: string): string => typed.trim().toLowerCase().replace(/\s+/g, "_");

/** The rows listed as extra details: all but the first row of each plain field of the type. */
export const extraRows = (rows: readonly FieldRow[], plainNames: ReadonlySet<string>): FieldRow[] =>
  rows.filter((row) => !(plainNames.has(row.name) && rows.find((r) => r.name === row.name) === row));

export const fixedValue = (rows: readonly FieldRow[], name: string): string => rows.find((r) => r.name === name)?.value ?? "";

export function setFixedRow(rows: readonly FieldRow[], name: string, value: string): FieldRow[] {
  const hit = rows.find((r) => r.name === name);
  if (hit) return rows.map((r) => (r === hit ? { ...r, value } : r));
  return [...rows, { key: nextKey(rows), name, value }];
}

export const patchRow = (rows: readonly FieldRow[], key: number, patch: Partial<FieldRow>): FieldRow[] =>
  rows.map((r) => (r.key === key ? { ...r, ...patch } : r));

export const addRow = (rows: readonly FieldRow[]): FieldRow[] => [...rows, { key: nextKey(rows), name: "", value: "" }];

export const toggleName = (names: ReadonlySet<string>, name: string, on: boolean): Set<string> => {
  const next = new Set(names);
  if (on) next.add(name);
  else next.delete(name);
  return next;
};

export interface FormWriteOptions {
  guard: ViewGuard;
  /** Shows why a write was refused. */
  fail: (message: string) => void;
  /** Shown when the engine refuses a stale write (`conflict`). */
  conflictText: string;
}

/** One engine call of a form under the guard. A `conflict` refusal is told apart by its code, never by its words. */
export function formAttempt<T>({ guard, fail, conflictText }: FormWriteOptions, work: () => Promise<T>): Promise<T | undefined> {
  let conflict = false;
  return guard(async () => {
    try {
      return await work();
    } catch (e) {
      conflict = e instanceof EngineError && e.code === "conflict";
      throw e;
    }
  }, (message) => fail(conflict ? conflictText : message));
}

export interface ItemSaveOptions extends FormWriteOptions {
  checkItem: TemplateClient["checkItem"];
  editItem: TemplateClient["editItem"];
  save: VaultClient["save"];
  /** True while the write itself runs. */
  writing: (on: boolean) => void;
}

export type ItemSaveResult = { error: ItemEditError } | { saved: ItemSummary | undefined };

/**
 * Saves a form: built first, checked against its record type, and written only when both pass. An existing item is
 * edited at its stored revision; a new one is created. `saved` is undefined when the engine refused.
 */
export async function saveItemForm(
  form: Omit<ItemEditFormInput<ItemKind>, "stored" | "storedSecrets">,
  item: ItemSummary | undefined,
  options: ItemSaveOptions,
): Promise<ItemSaveResult> {
  const built = buildItemEdit<ItemKind>({ ...form, stored: item, storedSecrets: item?.secret_fields ?? [] });
  if ("error" in built) return built;
  const { base, username, fields, meta, setSecrets, removeSecrets, keptSecrets } = built;

  // The record type is checked before anything is written. Stored secrets this save keeps count as present.
  const checked = await formAttempt(options, () => options.checkItem({ kind: base.kind, meta, fields, secrets: setSecrets, stored: keptSecrets }));
  if (!checked) return { saved: undefined };

  options.writing(true);
  const saved = await formAttempt(options, () =>
    item
      ? options.editItem(item, { ...base, username, set_secrets: setSecrets, remove_secrets: removeSecrets })
      : options.save({ ...base, ...(username ? { username } : {}), secrets: setSecrets }),
  );
  options.writing(false);
  return { saved };
}
