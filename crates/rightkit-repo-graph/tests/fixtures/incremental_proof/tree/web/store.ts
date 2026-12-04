export interface Store {
  get(key: string): string | undefined;
}

export class MemoryStore implements Store {
  private items = new Map<string, string>();

  get(key: string) {
    return this.items.get(key);
  }
}
