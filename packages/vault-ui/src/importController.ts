/**
 * An import, driven: choose the file, the destination and the choices, preview, then import. Only a preview made from the
 * current inputs can be imported: every change drops the preview, and one still running for old inputs is discarded.
 */
import { useRef } from "react";
import { preferDefault, type DefaultsClient } from "./defaults.js";
import {
  KEY_FILE_FORMATS,
  PASSWORD_FORMATS,
  type DuplicateMode,
  type FolderMode,
  type ImportCommitResult,
  type ImportFormat,
  type ImportPreviewResult,
  type ImportSource,
  type MigrationClient,
} from "./migration.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";
import type { Collection } from "./vault.js";

export interface ImportOptions {
  migration: Pick<MigrationClient, "preview" | "commit">;
  defaults: Pick<DefaultsClient, "newItemCollection">;
  guard: ViewGuard;
  collections: readonly Collection[];
  /** The host's own sealed format: the format is then fixed, and its passphrase is required. */
  sealedFormat?: string;
  onImported: () => void;
}

export interface ImportState {
  format: ImportFormat;
  path: string;
  keyFile: string;
  password: string;
  collection: string;
  folders: FolderMode;
  duplicates: DuplicateMode;
  preview: ImportPreviewResult | undefined;
  done: ImportCommitResult | undefined;
  busy: "preview" | "commit" | undefined;
  error: string;
}

export type ImportChoices = Pick<ImportState, "format" | "path" | "keyFile" | "password" | "collection" | "folders" | "duplicates">;

/** Which secrets the chosen format takes, and whether there is enough to preview. */
export function importNeeds(choices: ImportChoices, sealedFormat?: string) {
  const sealed = sealedFormat !== undefined;
  return {
    password: sealed || PASSWORD_FORMATS.includes(choices.format),
    keyFile: !sealed && KEY_FILE_FORMATS.includes(choices.format),
    ready: choices.path.trim() !== "" && (!sealed || choices.password !== ""),
  };
}

/** The source to send. A password or key file goes only to a format that takes one. */
export function importSource(choices: ImportChoices, sealedFormat?: string): ImportSource {
  const needs = importNeeds(choices, sealedFormat);
  const keyFile = choices.keyFile.trim();
  return {
    format: sealedFormat ?? choices.format,
    path: choices.path.trim(),
    ...(needs.password && choices.password !== "" ? { password: choices.password } : {}),
    ...(needs.keyFile && keyFile !== "" ? { keyFile } : {}),
    place: { collection: choices.collection || undefined, folders: choices.folders, duplicates: choices.duplicates },
  };
}

export function createImportController({ migration, defaults, guard, collections, sealedFormat, onImported }: ImportOptions) {
  const store = createStore<ImportState>({
    format: "nordpass_csv", path: "", keyFile: "", password: "", collection: collections[0]?.id ?? "",
    folders: "tags", duplicates: "skip", preview: undefined, done: undefined, busy: undefined, error: "",
  });
  /** Bumped by every change, so a preview still running for old inputs never lands on new ones. */
  let generation = 0;
  let running = false;

  const change = (patch: Partial<ImportChoices>) => {
    generation += 1;
    store.set({ ...patch, preview: undefined, done: undefined, error: "" });
  };
  const fail = (error: string) => store.set({ error });

  return {
    get: store.get,
    subscribe: store.subscribe,
    /** Imports start in the default collection, unless another one was picked first. */
    start: () => {
      running = true;
      defaults.newItemCollection(collections).then((id) => {
        if (!running || !id) return;
        const collection = preferDefault(store.get().collection, collections, id);
        if (collection === store.get().collection) return;
        // A destination change like any other: a preview made for the old one must not be imported into the new one.
        generation += 1;
        store.set({ collection, preview: undefined });
      }, () => undefined);
    },
    stop: () => { running = false; },
    change,
    /** Fills `field` from a picker. Cancelling changes nothing. */
    choose: async (field: "path" | "keyFile", pick: () => Promise<string | undefined>) => {
      const picked = await guard(pick, fail);
      if (picked) change({ [field]: picked });
    },
    preview: async () => {
      const mine = generation;
      store.set({ busy: "preview", error: "", done: undefined });
      const result = await guard(() => migration.preview(importSource(store.get(), sealedFormat)), fail);
      store.set({ busy: undefined });
      if (result && mine === generation) store.set({ preview: result });
    },
    /** Imports what was previewed. The password is dropped once it has worked. */
    commit: async () => {
      if (!store.get().preview) return;
      store.set({ busy: "commit", error: "" });
      const result = await guard(() => migration.commit(importSource(store.get(), sealedFormat)), fail);
      store.set({ busy: undefined });
      if (!result) return;
      store.set({ preview: undefined, password: "", done: result });
      onImported();
    },
  };
}

export type ImportController = ReturnType<typeof createImportController>;

/** One import for one view. The options are read when the view mounts; `onImported` is always the latest. */
export function useImport(options: ImportOptions) {
  const imported = useRef(options.onImported);
  imported.current = options.onImported;
  return useController<ImportState, ImportController>(() => createImportController({ ...options, onImported: () => imported.current() }));
}
