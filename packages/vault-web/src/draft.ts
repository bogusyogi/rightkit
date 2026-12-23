// What a save sends for an item a person typed. A mistake here loses a stored secret, so the rule lives in one place:
// every secret the item already has and the person did not replace is named in `keepSecrets`.

import { parseHttpsOrigins } from "./origins.js";
import type { ItemDraft, ItemKind, ItemSummary } from "./types.js";

export interface ItemDraftInput {
  /** The item being edited; absent when creating one. */
  readonly item?: (Pick<ItemSummary, "id" | "collection" | "fields" | "secretFields"> & { readonly kind?: ItemKind }) | undefined;
  /** The collection of a new item. An edited item stays in its own. */
  readonly collection: string;
  /** The kind of a new item. An edited item keeps its own. */
  readonly kind: ItemKind;
  readonly title: string;
  readonly username: string;
  /** The origins as typed, one per line. */
  readonly origins: string;
  /** Secrets typed or generated now, by name. An empty value means "not replaced". */
  readonly secrets: Readonly<Record<string, string>>;
}

export type ItemDraftResult =
  /** The title is empty or a typed origin was refused, so nothing is to be saved. */
  | { readonly ok: false }
  | { readonly ok: true; readonly draft: ItemDraft; readonly keepSecrets: string[] };

export function buildItemDraft(input: ItemDraftInput): ItemDraftResult {
  const parsed = parseHttpsOrigins(input.origins);
  const title = input.title.trim();
  if (parsed.bad || title === "") return { ok: false };
  const { item } = input;
  const secrets = Object.fromEntries(Object.entries(input.secrets).filter(([, value]) => value !== ""));
  const username = input.username.trim();
  return {
    ok: true,
    draft: {
      ...(item ? { id: item.id } : {}),
      collection: item?.collection ?? input.collection,
      kind: item?.kind ?? input.kind,
      title,
      ...(username !== "" ? { username } : {}),
      origins: parsed.origins,
      fields: item?.fields ?? {},
      secrets,
    },
    keepSecrets: item ? item.secretFields.filter((name) => !Object.hasOwn(secrets, name)) : [],
  };
}
