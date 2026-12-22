// The IndexedDB open takes the app's database name and its blocked sentence. A fake factory stands in for the browser.
import { test } from "node:test";
import assert from "node:assert/strict";
import { openIndexedDb, DB_VERSION, type IndexedDbNames } from "./idb.js";
import { StoreError } from "./store.js";

interface FakeRequest {
  onupgradeneeded?: () => void;
  onsuccess?: () => void;
  onerror?: () => void;
  onblocked?: () => void;
  result?: unknown;
}

function fakeFactory(): { factory: IDBFactory; opened: string[]; request: FakeRequest } {
  const opened: string[] = [];
  const request: FakeRequest = {};
  const factory = {
    open(name: string, version: number) {
      opened.push(`${name}@${version}`);
      return request;
    },
  };
  return { factory: factory as unknown as IDBFactory, opened, request };
}

const names: IndexedDbNames = { name: "app-database", blocked: "Close the other tabs and try again." };

test("opens the database the app names, at the package's version", () => {
  const { factory, opened } = fakeFactory();
  void openIndexedDb(factory, names);
  assert.deepEqual(opened, [`app-database@${DB_VERSION}`]);
});

test("refuses with the app's blocked sentence when another tab holds the old version", async () => {
  const { factory, request } = fakeFactory();
  const pending = openIndexedDb(factory, names);
  request.onblocked?.();
  await assert.rejects(pending, (e: unknown) =>
    e instanceof StoreError && e.code === "blocked" && e.message === "Close the other tabs and try again.");
});

test("refuses as unavailable when the browser refuses the open", async () => {
  const { factory, request } = fakeFactory();
  const pending = openIndexedDb(factory, names);
  request.onerror?.();
  await assert.rejects(pending, (e: unknown) => e instanceof StoreError && e.code === "unavailable");
});
