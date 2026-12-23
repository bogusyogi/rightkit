export interface TextRequestFetchOptions {
  invoke: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
  /** Native command that takes `{ request: { method, url, body } }` and answers `{ status, body }` (text). */
  command: string;
}

/**
 * A `fetch` for JSON APIs over a native text request command, so the webview needs no CORS or http plugin for
 * that host. Only the method, URL and a string body are passed on; the answer is read as JSON. For headers or
 * binary bodies use `createNativeFetch` of `@rightkit/tauri`.
 */
export function createTextRequestFetch({ invoke, command }: TextRequestFetchOptions): typeof fetch {
  return async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    const method = (init?.method ?? 'GET').toUpperCase();
    const body = typeof init?.body === 'string' ? init.body : undefined;
    const result = await invoke<{ status: number; body: string }>(command, {
      request: { method, url, body },
    });
    const nullBody = result.status === 204 || result.status === 205 || result.status === 304;
    return new Response(nullBody ? null : result.body, {
      status: result.status,
      headers: { 'content-type': 'application/json' },
    });
  };
}
