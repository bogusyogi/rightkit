import type { Principal } from '../auth.js';
import { config, type Env } from '../env.js';
import { HttpError, isObject, json, readJson } from '../http.js';
import { toHex } from './codec.js';
import { MAX_FILE_BYTES, MAX_FILES } from './limits.js';

/**
 * Sealed files attached to vault items. The client seals a file under a key of its own that is kept in the item, and names
 * it by a random id, so this worker holds a length and ciphertext. A stored file never changes: the same id with other
 * bytes is refused.
 *
 *   GET  /v2/files            -> {files: [{id, size, uploaded}]}   `uploaded` in Unix milliseconds
 *   GET  /v2/files/{id}       -> the sealed bytes
 *   POST /v2/files/{id}       the sealed bytes, with `content-length` and `x-rightkit-sha256`   -> {stored: true}
 *   POST /v2/files/delete     {ids: [...]}                         -> {deleted: n}
 *
 * The bytes pass straight to the blob store, which checks the SHA-256 and keeps nothing on a mismatch. They sit under the
 * account's own prefix, so erasing the account removes them.
 */

const ID = /^[0-9a-f]{32}$/;
const SHA256 = /^[0-9a-f]{64}$/;

export interface StoredFile {
  id: string;
  size: number;
  uploaded: number;
}

function store(env: Env): R2Bucket {
  if (!env.BLOBS) throw new HttpError(503, 'blob_store_unavailable', 'this worker stores no files');
  return env.BLOBS;
}

const prefixOf = (p: Principal): string => `${p.app}/${p.accountId}/v2-files/`;

export async function listFiles(env: Env, p: Principal): Promise<StoredFile[]> {
  const prefix = prefixOf(p);
  // One page is the whole list: an upload past MAX_FILES is refused.
  const page = await store(env).list({ prefix, limit: MAX_FILES });
  return page.objects.map((o) => ({ id: o.key.slice(prefix.length), size: o.size, uploaded: o.uploaded.getTime() }));
}

export async function routeFiles(req: Request, env: Env, p: Principal, path: string): Promise<Response> {
  if (path === '/v2/files') {
    if (req.method !== 'GET') throw new HttpError(405, 'method_not_allowed', 'use GET');
    return json({ files: await listFiles(env, p) });
  }
  const name = path.slice('/v2/files/'.length);
  if (name === 'delete') {
    if (req.method !== 'POST') throw new HttpError(405, 'method_not_allowed', 'use POST');
    const body = await readJson(req);
    const ids = isObject(body) && Array.isArray(body.ids) ? body.ids : [];
    if (ids.length < 1 || ids.length > MAX_FILES || !ids.every((id) => typeof id === 'string' && ID.test(id))) {
      throw new HttpError(400, 'bad_request', `ids must name 1 to ${MAX_FILES} files`);
    }
    await store(env).delete(ids.map((id) => prefixOf(p) + id));
    return json({ deleted: ids.length });
  }
  if (!ID.test(name)) throw new HttpError(404, 'not_found', 'unknown route');
  if (req.method === 'GET') return getFile(env, p, name);
  if (req.method === 'POST') return putFile(req, env, p, name);
  throw new HttpError(405, 'method_not_allowed', 'use GET or POST');
}

async function getFile(env: Env, p: Principal, id: string): Promise<Response> {
  const found = await store(env).get(prefixOf(p) + id);
  if (!found) throw new HttpError(404, 'file_missing', 'no such file');
  return new Response(found.body, {
    headers: {
      'content-type': 'application/octet-stream',
      'content-length': String(found.size),
      'cache-control': 'no-store',
      'x-content-type-options': 'nosniff',
    },
  });
}

async function putFile(req: Request, env: Env, p: Principal, id: string): Promise<Response> {
  const size = Number(req.headers.get('content-length') ?? '');
  const sha256 = req.headers.get('x-rightkit-sha256') ?? '';
  if (!Number.isSafeInteger(size) || size < 1 || !SHA256.test(sha256) || !req.body) {
    throw new HttpError(400, 'bad_request', 'a file needs content-length and x-rightkit-sha256');
  }
  if (size > MAX_FILE_BYTES) throw new HttpError(413, 'body_too_large', 'the file is too large');
  const blobs = store(env);
  const key = prefixOf(p) + id;
  const known = await blobs.head(key);
  if (known) {
    const same = known.checksums.sha256 !== undefined && toHex(new Uint8Array(known.checksums.sha256)) === sha256;
    if (!same) throw new HttpError(409, 'file_exists', 'other bytes are stored under that id');
    return json({ stored: true });
  }
  const files = await listFiles(env, p);
  const used = files.reduce((sum, file) => sum + file.size, 0);
  if (files.length >= MAX_FILES || used + size > config(env).fileCapBytes) {
    throw new HttpError(413, 'quota_exceeded', 'the account has no room for this file');
  }
  try {
    await blobs.put(key, req.body, { sha256 });
  } catch {
    throw new HttpError(400, 'bad_file', 'the bytes do not match x-rightkit-sha256, or were cut short');
  }
  return json({ stored: true });
}
