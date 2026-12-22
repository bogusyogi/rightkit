import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import { clearInterval, setInterval, type Timer } from 'node:timers';
import worker from '../index.js';
import { MAX_BODY_BYTES, type Env } from '../env.js';
import { MAX_FILE_BYTES } from '../v2/limits.js';

/**
 * HTTP front for the Worker. It binds where told (127.0.0.1 by default) and expects a TLS-terminating proxy in front:
 * the origin clients see is `publicOrigin`, and the Worker builds each request URL from it, so recovery proofs bind to
 * the address clients actually use, never to a Host header a caller chose.
 */

export interface ServeOptions {
  env: Env;
  host: string;
  /** 0 picks a free port; the bound port is on the result. */
  port: number;
  publicOrigin: string;
  /**
   * The header in which the proxy puts the client's address, in lower case. The proxy must overwrite or append to it; the last
   * address counts. Unset, the address of the connection is used, which behind a proxy is the proxy's for everyone.
   */
  clientIpHeader?: string;
  /** How often the scheduled work (tombstone compaction and housekeeping) runs. */
  compactEveryMs: number;
}

export interface RunningServer {
  readonly port: number;
  /** Runs the scheduled work now, exactly as the cron trigger would. */
  runScheduled(): Promise<void>;
  close(): Promise<void>;
}

/** Headers the proxy or Node sets for the connection, not the request; they are not forwarded. */
const NOT_FORWARDED = new Set(['host', 'content-length', 'connection', 'keep-alive', 'transfer-encoding', 'expect', 'cf-connecting-ip']);

class BodyTooLarge extends Error {}

/** Reads the body, refusing more than `cap` bytes before it is held in memory. */
async function readBody(req: IncomingMessage, cap: number): Promise<Uint8Array> {
  const declared = Number(req.headers['content-length'] ?? '0');
  if (Number.isFinite(declared) && declared > cap) throw new BodyTooLarge('body too large');
  const parts: Uint8Array[] = [];
  let total = 0;
  for await (const chunk of req) {
    total += chunk.byteLength;
    if (total > cap) throw new BodyTooLarge('body too large');
    parts.push(chunk);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.byteLength;
  }
  return out;
}

function requestHeaders(req: IncomingMessage): Headers {
  const headers = new Headers();
  for (const [name, value] of Object.entries(req.headers)) {
    if (value === undefined || NOT_FORWARDED.has(name)) continue;
    headers.set(name, Array.isArray(value) ? value.join(', ') : value);
  }
  return headers;
}

function errorResponse(res: ServerResponse, status: number, code: string, message: string): void {
  res.setHeader('content-type', 'application/json; charset=utf-8');
  res.setHeader('cache-control', 'no-store');
  res.setHeader('connection', 'close');
  res.writeHead(status);
  res.end(JSON.stringify({ error: { code, message } }));
}

/** The address the per-address limits count. A caller cannot choose it: `cf-connecting-ip` is never taken from the request. */
function clientAddress(req: IncomingMessage, header: string | undefined): string {
  const given = header === undefined ? undefined : req.headers[header];
  const last = (Array.isArray(given) ? given.join(',') : given)?.split(',').at(-1)?.trim();
  return last || (req.socket.remoteAddress ?? 'unknown');
}

async function handle(req: IncomingMessage, res: ServerResponse, opts: ServeOptions): Promise<void> {
  const { env, publicOrigin } = opts;
  let response: Response;
  try {
    const method = req.method ?? 'GET';
    // Only the path and query of the request target are kept; an absolute-form target or a `//host` path must not
    // move the origin. The origin string is concatenated, never resolved against a caller's text.
    const target = new URL(req.url ?? '/', publicOrigin);
    const url = new URL(`${new URL(publicOrigin).origin}${target.pathname}${target.search}`);
    // Every other route bounds its body again; an unauthenticated caller can only make this one read a file's worth.
    const cap = url.pathname.startsWith('/v2/files/') ? MAX_FILE_BYTES : MAX_BODY_BYTES;
    const body = method === 'GET' || method === 'HEAD' ? new Uint8Array(0) : await readBody(req, cap);
    const headers = requestHeaders(req);
    headers.set('cf-connecting-ip', clientAddress(req, opts.clientIpHeader));
    const init: RequestInit = { method, headers };
    if (body.byteLength > 0) {
      init.body = body as unknown as BodyInit;
      headers.set('content-length', String(body.byteLength));
    }
    response = await worker.fetch(new Request(url.toString(), init), env);
  } catch (e) {
    if (e instanceof BodyTooLarge) {
      errorResponse(res, 413, 'body_too_large', 'request body too large');
      return;
    }
    // Content-free: the error class only, as the Worker logs it.
    console.log(JSON.stringify({ event: 'sync.selfhost.request_error', error: e instanceof Error ? e.name : 'unknown' }));
    errorResponse(res, 500, 'internal', 'internal error');
    return;
  }
  const headers: Record<string, string> = {};
  response.headers.forEach((value, name) => {
    headers[name] = value;
  });
  const bytes = new Uint8Array(await response.arrayBuffer());
  res.writeHead(response.status, headers);
  res.end(bytes);
}

/** The scheduled work, as the Worker's `scheduled` handler starts it: housekeeping and compaction, awaited here. */
async function runScheduledWork(env: Env): Promise<void> {
  const pending: Promise<unknown>[] = [];
  const ctx = {
    waitUntil: (p: Promise<unknown>) => {
      pending.push(p);
    },
    passThroughOnException: () => undefined,
    props: {},
  };
  const event = { scheduledTime: Date.now(), cron: '17 3 * * *', noRetry: () => undefined };
  await worker.scheduled(event as unknown as ScheduledController, env, ctx as unknown as ExecutionContext);
  for (const result of await Promise.allSettled(pending)) {
    if (result.status === 'rejected') {
      const reason = result.reason as unknown;
      console.log(JSON.stringify({ event: 'sync.selfhost.scheduled_error', error: reason instanceof Error ? reason.name : 'unknown' }));
    }
  }
}

/** Starts the HTTP server and the compaction timer. The timer is unref'd, so it never keeps a process alive by itself. */
export async function serve(opts: ServeOptions): Promise<RunningServer> {
  const server: Server = createServer((req, res) => {
    handle(req, res, opts).catch(() => {
      // Only reached when writing the response itself failed; close the exchange and say nothing about the request.
      if (!res.writableEnded) res.end();
    });
  });
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(opts.port, opts.host, () => resolve());
  });
  const address = server.address();
  const port = typeof address === 'object' && address !== null ? address.port : 0;

  let timer: Timer | undefined = setInterval(() => {
    runScheduledWork(opts.env).catch(() => undefined);
  }, opts.compactEveryMs);
  timer.unref();

  return {
    port,
    runScheduled: () => runScheduledWork(opts.env),
    close: () =>
      new Promise<void>((resolve, reject) => {
        clearInterval(timer);
        timer = undefined;
        server.close((err) => (err ? reject(err) : resolve()));
        server.closeAllConnections();
      }),
  };
}
