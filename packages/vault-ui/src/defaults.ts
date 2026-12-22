/**
 * Account defaults, as the engine serves them (`vault.defaults.*`, window-only): the collection new items go to, and the
 * card and identity items that fill payment and address forms. An absent field means none.
 */
import type { EngineCall } from "./engine.js";
import type { Collection } from "./vault.js";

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
