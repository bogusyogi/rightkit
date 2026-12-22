/**
 * The save of an item created or edited in a form: which fields, secrets and details are sent, and which are kept.
 *
 * The engine replaces an item's fields and details as a whole, so anything the form does not show must be carried
 * through from the stored item: the fields the engine manages, the details that are not part of the record type, and the
 * filing. Secrets are never loaded into the form; a stored secret is kept unless it is ticked for removal or typed again.
 */

export type ItemMetaLike = { template?: string; favorite?: boolean; tags?: string[]; folder?: string; [other: string]: unknown };

/** A stored item as the form needs it: what is kept when the form is saved. */
export interface StoredItemLike {
  fields: Readonly<Record<string, string>>;
  meta?: ItemMetaLike;
}

export interface FieldRowLike {
  name: string;
  value: string;
}

export interface ItemEditFormInput<K extends string = string> {
  kind: K;
  collection: string;
  title: string;
  username: string;
  /** The rows of plain fields the form shows, in order. */
  rows: readonly FieldRowLike[];
  /** Field names the engine writes itself, across every record type. */
  managed: ReadonlySet<string>;
  /** The item being edited; undefined for a new item. */
  stored?: StoredItemLike | undefined;
  /** The names of the secrets the stored item has. */
  storedSecrets: readonly string[];
  /** Secret names the form shows (stored and extra), in order. */
  secretNames: readonly string[];
  /** Typed values of secrets, by name. An empty or missing value keeps the stored secret. */
  drafts: Readonly<Record<string, string>>;
  /** Stored secrets ticked for removal. */
  removed: ReadonlySet<string>;
  templateId?: string | undefined;
  favorite: boolean;
  /** Comma-separated. */
  tagsText: string;
  folder: string;
  /** One origin per line. */
  originsText: string;
}

export type ItemEditError = "name_missing" | "duplicate_name" | "reserved_name";

export interface ItemEdit<K extends string = string> {
  base: {
    collection: string;
    kind: K;
    title: string;
    origins: string[];
    fields: Record<string, string>;
    meta: ItemMetaLike;
  };
  username: string;
  fields: Record<string, string>;
  meta: ItemMetaLike;
  /** Typed secret values to store. */
  setSecrets: Record<string, string>;
  /** Stored secrets to delete. */
  removeSecrets: string[];
  /** Stored secrets the save keeps (for the record-type check before writing). */
  keptSecrets: string[];
}

/** The meta keys the form writes itself; everything else in a stored item's meta is carried through. */
const FILING_KEYS: ReadonlySet<string> = new Set(["template", "favorite", "tags", "folder"]);

function withoutFiling(meta: ItemMetaLike): ItemMetaLike {
  const kept: ItemMetaLike = {};
  for (const [key, value] of Object.entries(meta)) if (!FILING_KEYS.has(key)) kept[key] = value;
  return kept;
}

/** Builds the save for a form, or the first thing wrong with its field names. Nothing is written here. */
export function buildItemEdit<K extends string>(input: ItemEditFormInput<K>): ItemEdit<K> | { error: ItemEditError } {
  const named = input.rows.map((r) => ({ name: r.name.trim(), value: r.value }));
  if (named.some((r) => r.name === "" && r.value !== "")) return { error: "name_missing" };
  const seen = new Set<string>();
  for (const r of named) {
    if (r.name === "") continue;
    if (seen.has(r.name)) return { error: "duplicate_name" };
    seen.add(r.name);
  }
  if (named.some((r) => input.managed.has(r.name))) return { error: "reserved_name" };

  // The engine replaces an item's fields as a whole, so the fields it manages go back exactly as stored.
  const engineOwned = Object.fromEntries(Object.entries(input.stored?.fields ?? {}).filter(([name]) => input.managed.has(name)));
  const fields: Record<string, string> = {
    ...engineOwned,
    ...Object.fromEntries(named.filter((r) => r.name !== "" && r.value !== "").map((r) => [r.name, r.value] as const)),
  };

  const setSecrets = Object.fromEntries(
    input.secretNames
      .filter((n) => !input.removed.has(n) && (input.drafts[n] ?? "") !== "")
      .map((n) => [n, input.drafts[n] ?? ""] as const),
  );
  const removeSecrets = [...input.removed].filter((n) => input.storedSecrets.includes(n));
  const keptSecrets = input.storedSecrets.filter((n) => !input.removed.has(n));

  // Details that are not part of the record type, and the filing, are kept from the stored item.
  const tags = input.tagsText.split(",").map((t) => t.trim()).filter(Boolean);
  const meta: ItemMetaLike = {
    ...withoutFiling(input.stored?.meta ?? {}),
    ...(input.templateId ? { template: input.templateId } : {}),
    ...(input.favorite ? { favorite: true } : {}),
    ...(tags.length ? { tags } : {}),
    ...(input.folder.trim() ? { folder: input.folder.trim() } : {}),
  };

  const origins = input.originsText.split("\n").map((o) => o.trim()).filter(Boolean);
  return {
    base: { collection: input.collection, kind: input.kind, title: input.title.trim(), origins, fields, meta },
    username: input.username.trim(),
    fields,
    meta,
    setSecrets,
    removeSecrets,
    keptSecrets,
  };
}
