// The form that creates or edits an item: its fields, when it can be saved, and what a save does with the typed password.
// The kind of a stored item does not change, and a password lives here only until the save that takes it. The app owns the
// fields' markup, the labels and every sentence.
import { buildItemDraft } from "./draft.js";
import { createStore, type Observable } from "./observable.js";
import type { VaultSession } from "./session.js";
import type { ItemKind, ItemSummary } from "./types.js";

export interface ItemEditorFields {
  readonly title: string;
  readonly kind: ItemKind;
  readonly username: string;
  /** One per line. */
  readonly origins: string;
  /** Empty keeps the stored password of an edited item. */
  readonly password: string;
}

export interface ItemEditorState {
  readonly fields: ItemEditorFields;
  /** An edited item keeps its kind. */
  readonly kindLocked: boolean;
  /** There is a title, so the form can be submitted. */
  readonly ready: boolean;
  readonly busy: boolean;
  readonly error: string;
}

export interface ItemEditorOptions {
  /** The item being edited; absent when creating one. */
  readonly item?: ItemSummary | undefined;
  /** The collection of a new item. */
  readonly collection: string;
  readonly call: VaultSession["call"];
  /** The app's wording for a failure of the worker. */
  readonly describe: (error: unknown) => string;
  /** The app's wording for a refused website. */
  readonly refusedOrigins: string;
  readonly onSaved: (saved: ItemSummary) => void;
}

export interface ItemEditor extends Observable<ItemEditorState> {
  readonly set: <K extends keyof ItemEditorFields>(name: K, value: ItemEditorFields[K]) => void;
  readonly submit: () => Promise<void>;
}

export function createItemEditor(options: ItemEditorOptions): ItemEditor {
  const { item } = options;
  const fields: ItemEditorFields = {
    title: item?.title ?? "",
    kind: item?.kind ?? "login",
    username: item?.username ?? "",
    origins: item?.origins.join("\n") ?? "",
    password: "",
  };
  const store = createStore<ItemEditorState>({ fields, kindLocked: item !== undefined, ready: fields.title.trim() !== "", busy: false, error: "" });
  const put = (next: ItemEditorFields): void => store.set({ fields: next, ready: next.title.trim() !== "" });

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    set(name, value) {
      if (name === "kind" && item !== undefined) return;
      put({ ...store.getState().fields, [name]: value });
    },
    async submit() {
      const { fields: typed, ready, busy } = store.getState();
      if (!ready || busy) return;
      // Which stored secrets are carried over is `buildItemDraft`'s rule; the page never fetches them for a save.
      const built = buildItemDraft({
        item,
        collection: options.collection,
        kind: typed.kind,
        title: typed.title,
        username: typed.username,
        origins: typed.origins,
        secrets: { password: typed.password },
      });
      if (!built.ok) {
        store.set({ error: options.refusedOrigins });
        return;
      }
      store.set({ busy: true, error: "" });
      try {
        const saved = await options.call("save_item", { draft: built.draft, keepSecrets: built.keepSecrets });
        put({ ...store.getState().fields, password: "" });
        options.onSaved(saved);
      } catch (e) {
        store.set({ error: options.describe(e) });
      } finally {
        store.set({ busy: false });
      }
    },
  };
}
