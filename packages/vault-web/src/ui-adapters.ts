// The web vault's worker commands in the shapes the headless views of @rightkit/vault-ui ask for: the generator, create
// and unlock, search, one-time codes, the default collection and a secret read. This package does not depend on that one;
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

export interface UnlockViewSources {
  readonly vault: {
    create: (password: string) => Promise<{ account: string; secret_key: string }>;
    unlock: (password: string, secretKey?: string) => Promise<unknown>;
    unlockDevice: () => Promise<never>;
  };
  /** A temporary web session never stores the Secret Key, so every unlock asks for it and a new vault does not. */
  readonly needKey: boolean;
  /** A refused attempt is corrected, not typed again. */
  readonly keepTypedOnFailure: boolean;
  readonly onUnlocked: () => void;
}

/**
 * What `createUnlock` needs over a web session. A refusal keeps its code and takes the app's sentence as its message. A new
 * vault is opened when the person acknowledges its kit; an unlock opens, or holds, the vault itself.
 */
export function unlockViewSources(
  session: Pick<VaultSession, "call" | "unlock" | "opened">,
  options: { readonly creating: boolean; readonly describe: (error: unknown) => string },
): UnlockViewSources {
  let made: { readonly account: string } | undefined;
  const worded = async <T>(work: () => Promise<T>): Promise<T> => {
    try {
      return await work();
    } catch (error) {
      throw Object.assign(new Error(options.describe(error)), { code: codeOf(error) });
    }
  };
  return {
    needKey: !options.creating,
    keepTypedOnFailure: true,
    vault: {
      create: (password) =>
        worded(async () => {
          const enrolled = await session.call("enroll", { password });
          made = { account: enrolled.account };
          return { account: enrolled.account, secret_key: enrolled.kit };
        }),
      unlock: (password, secretKey) => worded(() => session.unlock(password, secretKey)),
      unlockDevice: () => Promise.reject(new Error("A browser has no device unlock.")),
    },
    onUnlocked: () => {
      if (!made) return;
      const { account } = made;
      made = undefined;
      session.opened(account);
    },
  };
}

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
