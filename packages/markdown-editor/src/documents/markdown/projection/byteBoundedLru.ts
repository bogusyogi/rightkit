/** An LRU map bounded by approximate retained bytes instead of entry count. Each entry
 *  carries a caller-supplied size estimate. Inserting evicts least-recently-used entries until the
 *  total fits `maxBytes`, but the entry just inserted (the current revision) is always kept, even
 *  when it alone exceeds the budget. */
export class ByteBoundedLru<K, V> {
  private readonly entries = new Map<K, { value: V; bytes: number }>();
  private total = 0;

  constructor(private maxBytes: number) {}

  get(key: K): V | undefined {
    const hit = this.entries.get(key);
    if (!hit) return undefined;
    this.entries.delete(key);
    this.entries.set(key, hit);
    return hit.value;
  }

  set(key: K, value: V, bytes: number): void {
    const prior = this.entries.get(key);
    if (prior) {
      this.total -= prior.bytes;
      this.entries.delete(key);
    }
    const size = Math.max(0, Number.isFinite(bytes) ? bytes : 0);
    this.entries.set(key, { value, bytes: size });
    this.total += size;
    this.evict();
  }

  setMaxBytes(maxBytes: number): void {
    this.maxBytes = maxBytes;
    this.evict();
  }

  clear(): void {
    this.entries.clear();
    this.total = 0;
  }

  get bytes(): number {
    return this.total;
  }

  get size(): number {
    return this.entries.size;
  }

  private evict(): void {
    // Map iterates oldest first; the newest entry is never a candidate.
    while (this.total > this.maxBytes && this.entries.size > 1) {
      const oldest = this.entries.keys().next();
      if (oldest.done) break;
      const entry = this.entries.get(oldest.value);
      this.entries.delete(oldest.value);
      if (entry) this.total -= entry.bytes;
    }
  }
}
