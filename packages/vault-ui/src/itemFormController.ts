/**
 * The controller of the create-or-edit item form: the typed values, the record types, the checked save and the move to
 * trash. Typed secrets live only in this state and are sent once. An existing secret is never loaded. The app draws the
 * form and supplies the words for what can be wrong.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useDefaultCollection, type DefaultsClient } from "./defaults.js";
import type { ItemEditError } from "./itemEdit.js";
import {
  addRow, extraRows, fixedValue, formAttempt, itemFormShape, loadedForm, managedNames, patchRow, saveItemForm,
  secretFieldName, setFixedRow, toggleName, withTemplateRows, type FieldRow,
} from "./itemForm.js";
import type { ViewGuard } from "./records.js";
import { createStore } from "./requestQueue.js";
import type { RecordTemplate, TemplateClient } from "./templates.js";
import type { Collection, ItemKind, ItemSummary, VaultClient } from "./vault.js";

export interface ItemFormWords {
  secretNameMissing: string;
  /** The engine refused a stale write. */
  conflict: string;
  edit: Readonly<Record<ItemEditError, string>>;
}

export interface ItemFormSources {
  guard: ViewGuard;
  client: Pick<TemplateClient, "listTemplates" | "checkItem" | "editItem" | "trashItem">;
  save: VaultClient["save"];
  /** The item being edited; none creates one. */
  item?: ItemSummary;
  /** Called with the saved item, or nothing after a move to trash. */
  onSaved: (saved?: ItemSummary) => void;
  words: ItemFormWords;
  /** A secret to open the generator for as the form opens, such as `password` when a new one is asked for. */
  generateFor?: string;
}

export interface ItemFormState {
  templates: RecordTemplate[];
  ready: boolean;
  loadError: string;
  templateId: string | undefined;
  title: string;
  kind: ItemKind;
  username: string;
  origins: string;
  favorite: boolean;
  tagsText: string;
  folder: string;
  rows: FieldRow[];
  drafts: Record<string, string>;
  extraSecrets: string[];
  newSecretName: string;
  removed: ReadonlySet<string>;
  /** The secret a generator was opened for. */
  generatingFor: string | undefined;
  confirmDelete: boolean;
  error: string;
  busy: boolean;
}

export function createItemForm({ guard, client, save, item, onSaved, words, generateFor }: ItemFormSources) {
  const store = createStore<ItemFormState>({
    templates: [],
    ready: false,
    loadError: "",
    templateId: item?.meta.template,
    title: item?.title ?? "",
    kind: item?.kind ?? "login",
    username: item?.username ?? "",
    origins: item?.origins.join("\n") ?? "",
    favorite: item?.meta.favorite ?? false,
    tagsText: (item?.meta.tags ?? []).join(", "),
    folder: item?.meta.folder ?? "",
    rows: Object.entries(item?.fields ?? {}).map(([name, value], key) => ({ key, name, value })),
    drafts: {},
    extraSecrets: [],
    newSecretName: "",
    removed: new Set<string>(),
    generatingFor: generateFor,
    confirmDelete: false,
    error: "",
    busy: false,
  });
  const get = store.get;
  const set = store.set;
  const writes = { guard, fail: (error: string) => set({ error }), conflictText: words.conflict };

  /** What the chosen record type and the stored item make the form show. */
  const shape = () => {
    const { templates, templateId, extraSecrets, rows, ready } = get();
    const template = templates.find((t) => t.id === templateId);
    const found = itemFormShape(template, item, extraSecrets);
    // No rows are listed before the record types are known, so the managed fields never show.
    return { ...found, template, extraRows: ready ? extraRows(rows, found.plainNames) : [] };
  };

  return {
    getState: get,
    subscribe: store.subscribe,
    shape,
    /** Reads the record types. Returns a cancel, after which the reply is dropped. */
    load: () => {
      let live = true;
      void (async () => {
        const list = await guard(client.listTemplates, (loadError) => set({ loadError }));
        if (!live || !list) return;
        const templateId = loadedForm(list, get().templateId, item, []).templateId;
        set({ templates: list, templateId, rows: loadedForm(list, templateId, item, get().rows).rows, ready: true });
      })();
      return () => { live = false; };
    },
    setTitle: (title: string) => set({ title }),
    setUsername: (username: string) => set({ username }),
    setOrigins: (origins: string) => set({ origins }),
    setFavorite: (favorite: boolean) => set({ favorite }),
    setTagsText: (tagsText: string) => set({ tagsText }),
    setFolder: (folder: string) => set({ folder }),
    chooseTemplate: (templateId: string) => {
      const next = get().templates.find((t) => t.id === templateId);
      set(next ? { templateId, kind: next.kind, rows: withTemplateRows(get().rows, next.fields) } : { templateId });
    },
    fixedValue: (name: string) => fixedValue(get().rows, name),
    setFixed: (name: string, value: string) => set({ rows: setFixedRow(get().rows, name, value) }),
    setRow: (key: number, patch: Partial<FieldRow>) => set({ rows: patchRow(get().rows, key, patch) }),
    removeRow: (key: number) => set({ rows: get().rows.filter((row) => row.key !== key) }),
    addRow: () => set({ rows: addRow(get().rows) }),
    setDraft: (name: string, value: string) => set({ drafts: { ...get().drafts, [name]: value } }),
    toggleRemoved: (name: string, on: boolean) => set({ removed: toggleName(get().removed, name, on) }),
    setNewSecretName: (newSecretName: string) => set({ newSecretName }),
    addSecretField: () => {
      const clean = secretFieldName(get().newSecretName);
      if (!clean) { set({ error: words.secretNameMissing }); return; }
      if (shape().secretNames.includes(clean)) return;
      set({ extraSecrets: [...get().extraSecrets, clean], newSecretName: "", error: "" });
    },
    openGenerator: (name: string) => set({ generatingFor: name }),
    closeGenerator: () => set({ generatingFor: undefined }),
    askDelete: () => set({ confirmDelete: true }),
    cancelDelete: () => set({ confirmDelete: false }),
    /** Builds the save, checks it against the record type, and only then writes. */
    save: async (collection: string): Promise<void> => {
      set({ error: "" });
      const s = get();
      const result = await saveItemForm(
        {
          kind: s.kind, collection, title: s.title, username: s.username, rows: s.rows, managed: managedNames(s.templates),
          secretNames: shape().secretNames, drafts: s.drafts, removed: s.removed, templateId: s.templateId, favorite: s.favorite,
          tagsText: s.tagsText, folder: s.folder, originsText: s.origins,
        },
        item,
        { ...writes, checkItem: client.checkItem, editItem: client.editItem, save, writing: (busy) => set({ busy }) },
      );
      if ("error" in result) { set({ error: words.edit[result.error] }); return; }
      if (result.saved) { set({ drafts: {} }); onSaved(result.saved); }
    },
    /** Moves the edited item to trash. */
    trash: async (): Promise<void> => {
      if (!item) return;
      set({ confirmDelete: false });
      const done = await formAttempt(writes, () => client.trashItem(item.id));
      if (done) onSaved(undefined);
    },
  };
}

/**
 * `createItemForm` for a React view, with the collection a new item starts in. Sources other than `onSaved` are read once:
 * key the view by the item.
 */
export function useItemForm({ defaults, collections, ...sources }: ItemFormSources & {
  defaults: Pick<DefaultsClient, "newItemCollection">;
  collections: readonly Collection[];
}) {
  const savedRef = useRef(sources.onSaved);
  useEffect(() => {
    savedRef.current = sources.onSaved;
  }, [sources.onSaved]);
  const [form] = useState(() => createItemForm({ ...sources, onSaved: (saved) => savedRef.current(saved) }));
  useEffect(() => form.load(), [form]);
  const state = useSyncExternalStore(form.subscribe, form.getState);
  const [collection, setCollection] = useDefaultCollection(defaults, collections, sources.item?.collection);
  const { getState: _getState, subscribe: _subscribe, shape, load: _load, save, ...actions } = form;
  return {
    ...state, ...shape(), ...actions, collection, setCollection,
    canSave: !state.busy && state.ready && state.title.trim() !== "" && collection !== "",
    save: () => save(collection),
  };
}
