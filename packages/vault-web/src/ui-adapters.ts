// The web vault's worker commands in the shapes the headless views of @rightkit/vault-ui ask for: the generator, search, one-time codes, the default collection and a secret read. This package does not depend on that one;
// the shapes match structurally.
import type { VaultSession } from "./session.js";
import type { ItemSummary, PasswordOptions, SearchHit } from "./types.js";

type Call = VaultSession["call"];

/** The code a refusal carries, when it carries one. */
const codeOf = (error: unknown): string | undefined => {
  const code = (error as { code?: unknown } | null | undefined)?.code;
  return typeof code === "string" ? code : undefined;
};

/** A view guard that words a refusal with the app's sentences. A lock is already applied by the session's `call`. */
export function describedGuard(describe: (error: unknown) => string): <T>(work: () => Promise<T>, fail?: (message: string) => void) => Promise<T | undefined> {
  return async <T>(work: () => Promise<T>, fail?: (message: string) => void): Promise<T | undefined> => {
    try {
      return await work();
    } catch (error) {
      fail?.(describe(error));
      return undefined;
    }
  };
}

export const generatorVault = (call: Call): { generate: (options?: PasswordOptions) => Promise<string> } => ({
  generate: async (options = {}) => (await call("generate", { options })).value,
});

export const searchSource = (call: Call): { items: (request: { readonly text: string }) => Promise<readonly SearchHit[]> } => ({
  items: (request) => call("query_metadata", { query: request.text }),
});

/** The one-time code of an item. The worker reports no period; 30 is the usual one and no view reads it here. */
export const totpReader = (call: Call, id: string) => async (): Promise<{ code: string; valid_for_seconds: number; period: number }> => {
  const { code, validForSeconds } = await call("totp", { id });
  return { code, valid_for_seconds: validForSeconds, period: 30 };
};

/** One secret field, read for one reveal or copy. */
export const secretReader = (call: Call, id: string, field: string) => async (): Promise<string> => (await call("prepare_reveal", { id, field })).value;

export const itemReader = (call: Call, id: string) => (): Promise<ItemSummary> => call("get_item", { id });

/** The first collection is where a new item goes. */
export const firstCollection = (call: Call, onError: (error: unknown) => void): { newItemCollection: () => Promise<string | undefined> } => ({
  newItemCollection: async () => {
    try {
      return (await call("collections", {}))[0]?.id;
    } catch (error) {
      onError(error);
      return undefined;
    }
  },
});
