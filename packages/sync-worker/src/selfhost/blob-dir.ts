import { mkdir, readdir, readFile, rename, stat, unlink, writeFile } from 'node:fs/promises';
import { sha256Hex, toArrayBuffer } from '../base64.js';

/**
 * Directory stand-in for the R2 calls the Worker makes: `get`, `head`, `put`, `delete` and `list({prefix, limit, cursor})`.
 * A file is named by the SHA-256 of its object key, so no key becomes a path and no caller can reach outside the
 * directory. The key itself is kept in a sidecar file (`<hash>.key`), which is what `list` reads. Bodies are written to a
 * temporary name and renamed, so a reader never sees a partial body.
 */

export interface BlobObject {
  key: string;
  size: number;
  body: ReadableStream | null;
  arrayBuffer(): Promise<ArrayBuffer>;
}

export interface BlobHead {
  key: string;
  size: number;
  checksums: { sha256?: ArrayBuffer };
}

export interface BlobPage {
  objects: { key: string; size: number; uploaded: Date }[];
  truncated: boolean;
  cursor?: string;
}

const LIST_LIMIT = 1000;

function isMissing(e: unknown): boolean {
  return (e as { code?: unknown } | null)?.code === 'ENOENT';
}

async function readIfPresent(path: string): Promise<Uint8Array | null> {
  try {
    return await readFile(path);
  } catch (e) {
    if (isMissing(e)) return null;
    throw e;
  }
}

async function removeIfPresent(path: string): Promise<void> {
  try {
    await unlink(path);
  } catch (e) {
    if (!isMissing(e)) throw e;
  }
}

export class DirBlobStore {
  private constructor(private readonly dir: string) {}

  /** Opens (and creates) the directory. */
  static async open(dir: string): Promise<DirBlobStore> {
    await mkdir(dir, { recursive: true });
    return new DirBlobStore(dir);
  }

  async get(key: string): Promise<BlobObject | null> {
    const bytes = await readIfPresent(`${this.dir}/${await sha256Hex(key)}.blob`);
    if (bytes === null) return null;
    return {
      key,
      size: bytes.byteLength,
      body: new Response(toArrayBuffer(bytes)).body,
      arrayBuffer: async () => toArrayBuffer(bytes),
    };
  }

  /** The checksum is computed from the stored body, so it holds for every body, unlike in R2. */
  async head(key: string): Promise<BlobHead | null> {
    const bytes = await readIfPresent(`${this.dir}/${await sha256Hex(key)}.blob`);
    if (bytes === null) return null;
    return { key, size: bytes.byteLength, checksums: { sha256: await crypto.subtle.digest('SHA-256', toArrayBuffer(bytes)) } };
  }

  /** With `sha256` (hex) a body that does not match is refused and nothing is stored, as in R2. */
  async put(key: string, body: ArrayBuffer | ReadableStream, options: { sha256?: string } = {}): Promise<void> {
    const value = body instanceof ArrayBuffer ? body : await new Response(body).arrayBuffer();
    if (options.sha256 !== undefined && (await sha256Hex(new Uint8Array(value))) !== options.sha256) {
      throw new Error('sha256 mismatch');
    }
    const stem = await sha256Hex(key);
    const suffix = Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, '0')).join('');
    const tmp = `${this.dir}/${stem}.${suffix}.part`;
    await writeFile(tmp, new Uint8Array(value));
    await rename(tmp, `${this.dir}/${stem}.blob`);
    await writeFile(`${this.dir}/${stem}.key`, new TextEncoder().encode(key));
  }

  /** Accepts one key or a list. A missing key is not an error, as in R2. */
  async delete(keys: string | string[]): Promise<void> {
    for (const key of Array.isArray(keys) ? keys : [keys]) {
      const stem = await sha256Hex(key);
      // The sidecar goes first, so a listing never shows a key whose body is already gone.
      await removeIfPresent(`${this.dir}/${stem}.key`);
      await removeIfPresent(`${this.dir}/${stem}.blob`);
    }
  }

  /**
   * Keys with the prefix, in key order, after `cursor` (the last key of the previous page). Cursors are keys, not
   * offsets, so deleting the listed keys between pages cannot make a page skip one.
   */
  async list(options: { prefix?: string; limit?: number; cursor?: string }): Promise<BlobPage> {
    const prefix = options.prefix ?? '';
    const limit = Math.min(Math.max(1, options.limit ?? LIST_LIMIT), LIST_LIMIT);
    const after = options.cursor ?? '';
    const keys: string[] = [];
    for (const name of await readdir(this.dir)) {
      if (!name.endsWith('.key')) continue;
      const raw = await readIfPresent(`${this.dir}/${name}`);
      if (raw === null) continue;
      const key = new TextDecoder().decode(raw);
      if (key.startsWith(prefix) && key > after) keys.push(key);
    }
    keys.sort();
    const page = keys.slice(0, limit);
    const truncated = keys.length > limit;
    const objects: BlobPage['objects'] = [];
    for (const key of page) {
      try {
        const found = await stat(`${this.dir}/${await sha256Hex(key)}.blob`);
        objects.push({ key, size: found.size, uploaded: found.mtime });
      } catch (e) {
        if (!isMissing(e)) throw e;
      }
    }
    return {
      objects,
      truncated,
      cursor: truncated ? page[page.length - 1] : undefined,
    };
  }
}
