import { MemoryStore } from "./store";

export function boot() {
  const store = new MemoryStore();
  return store.get("name");
}
