/**
 * Account defaults, as the engine serves them (`vault.defaults.*`, window-only): the collection new items go to, and the
 * card and identity items that fill payment and address forms. An absent field means none.
 */
import { useEffect, useState } from "react";
import type { EngineCall } from "./engine.js";
import type { ViewGuard } from "./records.js";
import type { Collection, ItemSummary } from "./vault.js";

/** The commands of the defaults client. */
export type DefaultsCommand = "vault.defaults.get" | "vault.defaults.set";

export interface AccountDefaults {
  collection?: string;
  card?: string;
  identity?: string;
}

export function createDefaultsClient(call: EngineCall<DefaultsCommand>) {
  const get = () => call<AccountDefaults>("vault.defaults.get");
  return {
    get,
    /** Sends every field; null clears one. The engine refuses an item or collection it reserves for agents. */
    set: (next: AccountDefaults) =>
      call<AccountDefaults>("vault.defaults.set", {
        collection: next.collection ?? null,
        card: next.card ?? null,
        identity: next.identity ?? null,
      }),
    /** Where a new item goes: the default collection while it exists, else the first one. */
    newItemCollection: async (collections: readonly Collection[]): Promise<string | undefined> => {
      const { collection } = await get();
      return collections.some((c) => c.id === collection) ? collection : collections[0]?.id;
    },
  };
}

export type DefaultsClient = ReturnType<typeof createDefaultsClient>;

/** The default collection takes over only while the choice is still the first one: never over a person's own pick. */
export const preferDefault = (chosen: string, collections: readonly Collection[], preferred: string): string =>
  chosen === (collections[0]?.id ?? "") ? preferred : chosen;

/**
 * The collection a new item goes to, as state. It starts at `current`; without one it starts at the first collection and
 * moves to the default once that is read, unless another was picked first. Read once, when the view mounts.
 */
export function useDefaultCollection(client: Pick<DefaultsClient, "newItemCollection">, collections: readonly Collection[], current?: string) {
  const [collection, setCollection] = useState(current ?? collections[0]?.id ?? "");
  useEffect(() => {
    if (current !== undefined) return undefined;
    let live = true;
    client.newItemCollection(collections).then((id) => {
      if (live && id) setCollection((now) => preferDefault(now, collections, id));
    }, () => undefined);
    return () => { live = false; };
  }, []);
  return [collection, setCollection] as const;
}

/** An item as a default can name it. */
export interface DefaultOption {
  id: string;
  title: string;
}

/** The chosen defaults as a form holds them: an empty string means none. */
export interface DefaultChoice {
  collection: string;
  card: string;
  identity: string;
}

export interface DefaultChoices {
  collections: Collection[];
  cards: DefaultOption[];
  identities: DefaultOption[];
  chosen: DefaultChoice;
}

export const toDefaultChoice = (current: AccountDefaults): DefaultChoice => ({
  collection: current.collection ?? "",
  card: current.card ?? "",
  identity: current.identity ?? "",
});

export const toAccountDefaults = (chosen: DefaultChoice): AccountDefaults => ({
  collection: chosen.collection || undefined,
  card: chosen.card || undefined,
  identity: chosen.identity || undefined,
});

/** The three reads a defaults form needs, each under the guard. Undefined when any of them was refused. */
export async function readDefaultChoices(
  guard: ViewGuard,
  reads: { collections: () => Promise<Collection[]>; items: () => Promise<ItemSummary[]>; current: () => Promise<AccountDefaults> },
  fail: (message: string) => void,
): Promise<DefaultChoices | undefined> {
  const collections = await guard(reads.collections, fail);
  const items = await guard(reads.items, fail);
  const current = await guard(reads.current, fail);
  if (!collections || !items || !current) return undefined;
  const of = (kind: ItemSummary["kind"]) => items.filter((i) => i.kind === kind).map((i) => ({ id: i.id, title: i.title }));
  return { collections, cards: of("card"), identities: of("identity"), chosen: toDefaultChoice(current) };
}
