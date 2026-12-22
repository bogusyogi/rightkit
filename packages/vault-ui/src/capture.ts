/**
 * A login captured by the browser extension, turned into the vault write the owner confirms. A capture is never saved on
 * its own: this plans the write, and the host sends it after the owner's confirmation.
 */

/** A captured login as the engine hands it over. The password is a secret: it goes only into the write. */
export interface CapturedLoginLike {
  origin: string;
  title?: string | null;
  username?: string | null;
  password: string;
  /** The stored item this capture matches, when the engine found one. */
  item_id?: string | null;
}

/** A stored login as the planner needs it. */
export interface StoredLoginLike {
  id: string;
  collection: string;
  kind: string;
  title: string;
  username: string | null;
  origins: string[];
  fields: Record<string, string>;
}

export interface CapturedUpdate<T extends StoredLoginLike = StoredLoginLike> {
  op: "update";
  current: T;
  edit: {
    collection: string;
    kind: T["kind"];
    title: string;
    username: string | undefined;
    origins: string[];
    fields: Record<string, string>;
    secrets: { password: string };
    removeSecrets: string[];
  };
}

export interface CapturedCreate {
  op: "create";
  input: {
    collection: string;
    kind: "login";
    title: string;
    username: string | undefined;
    origins: string[];
    fields: Record<string, string>;
    secrets: { password: string };
  };
}

/** The stored login a capture refers to, when it names one that exists. */
export function matchCapture<T extends { id: string }>(capture: CapturedLoginLike, items: readonly T[]): T | undefined {
  return capture.item_id ? items.find((i) => i.id === capture.item_id) : undefined;
}

/**
 * Plans the write for a capture. An update keeps the stored item's collection, title and origins, takes the captured
 * username when there is one, and replaces only the password. A new login goes to `newCollection`, the default
 * collection the caller resolved; with none it is an error and nothing is planned.
 */
export function planCapturedLogin<T extends StoredLoginLike>(
  capture: CapturedLoginLike,
  matched: T | undefined,
  newCollection: string | undefined,
): CapturedUpdate<T> | CapturedCreate | { error: "no_collection" } {
  if (matched) {
    return {
      op: "update",
      current: matched,
      edit: {
        collection: matched.collection,
        kind: matched.kind,
        title: matched.title,
        username: capture.username || matched.username || undefined,
        origins: matched.origins,
        fields: matched.fields,
        secrets: { password: capture.password },
        removeSecrets: [],
      },
    };
  }
  if (!newCollection) return { error: "no_collection" };
  return {
    op: "create",
    input: {
      collection: newCollection,
      kind: "login",
      title: capture.title || capture.origin,
      username: capture.username || undefined,
      origins: capture.origin ? [capture.origin] : [],
      fields: {},
      secrets: { password: capture.password },
    },
  };
}
