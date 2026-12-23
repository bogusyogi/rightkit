// What the pane beside the item list shows, which item is selected, and what a save and a delete leave behind. The app maps
// each mode to its markup.
import { createStore, type Observable } from "./observable.js";
import type { VaultSession } from "./session.js";
import type { ItemSummary } from "./types.js";

export type ItemPaneMode =
  | { readonly kind: "view" }
  | { readonly kind: "new" }
  | { readonly kind: "edit"; readonly item: ItemSummary }
  | { readonly kind: "delete"; readonly item: ItemSummary }
  | { readonly kind: "generator" };

export interface ItemPaneState {
  readonly mode: ItemPaneMode;
  readonly selected: string | undefined;
  /** Moves after a save or a delete, so the list and the open item are read again. */
  readonly version: number;
  readonly error: string;
}

export interface ItemPaneOptions {
  readonly call: VaultSession["call"];
  /** The app's wording for a failure. */
  readonly describe: (error: unknown) => string;
}

export interface ItemPane extends Observable<ItemPaneState> {
  /** Show one item. */
  readonly select: (id: string) => void;
  readonly create: () => void;
  readonly generator: () => void;
  readonly edit: (item: ItemSummary) => void;
  readonly confirmDelete: (item: ItemSummary) => void;
  /** Back to the selected item, or to nothing. */
  readonly close: () => void;
  readonly saved: (item: ItemSummary) => void;
  /** Delete the item that `confirmDelete` asked about. */
  readonly remove: () => Promise<void>;
  /** A failure of something shown beside the list, worded like the pane's own. */
  readonly fail: (error: unknown) => void;
  /** Drop the shown failure, for example when the person searches again. */
  readonly clearError: () => void;
}

export function createItemPane(options: ItemPaneOptions): ItemPane {
  const store = createStore<ItemPaneState>({ mode: { kind: "view" }, selected: undefined, version: 0, error: "" });
  let removing = false;
  const show = (mode: ItemPaneMode): void => store.set({ mode, error: "" });

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    select: (id) => store.set({ selected: id, mode: { kind: "view" }, error: "" }),
    create: () => store.set({ selected: undefined, mode: { kind: "new" }, error: "" }),
    generator: () => show({ kind: "generator" }),
    edit: (item) => show({ kind: "edit", item }),
    confirmDelete: (item) => show({ kind: "delete", item }),
    close: () => show({ kind: "view" }),
    saved: (item) => store.set({ selected: item.id, mode: { kind: "view" }, version: store.getState().version + 1, error: "" }),
    async remove() {
      const { mode } = store.getState();
      if (mode.kind !== "delete" || removing) return;
      removing = true;
      store.set({ error: "" });
      try {
        await options.call("delete_item", { id: mode.item.id });
        store.set({ selected: undefined, mode: { kind: "view" }, version: store.getState().version + 1 });
      } catch (e) {
        store.set({ error: options.describe(e) });
      } finally {
        removing = false;
      }
    },
    fail: (error) => store.set({ error: options.describe(error) }),
    clearError: () => store.set({ error: "" }),
  };
}
