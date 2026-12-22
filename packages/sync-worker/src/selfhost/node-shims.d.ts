/*
 * Minimal type declarations for the Node built-ins the self-hosted build uses (src/selfhost/). They are declared here,
 * not imported from @types/node, so the package keeps its current dependency set. Only the members the code calls
 * are declared; the runtime is Node 26 with the built-in node:sqlite.
 */

declare module 'node:sqlite' {
  export interface RunResult {
    changes: number | bigint;
    lastInsertRowid: number | bigint;
  }
  export interface StatementSync {
    run(...params: unknown[]): RunResult;
    all(...params: unknown[]): Record<string, unknown>[];
  }
  export class DatabaseSync {
    constructor(path: string);
    exec(sql: string): void;
    prepare(sql: string): StatementSync;
    close(): void;
  }
}

declare module 'node:fs/promises' {
  export function readFile(path: string): Promise<Uint8Array>;
  export function writeFile(path: string, data: Uint8Array): Promise<void>;
  export function rename(from: string, to: string): Promise<void>;
  export function unlink(path: string): Promise<void>;
  export function readdir(path: string): Promise<string[]>;
  export function stat(path: string): Promise<{ size: number; mtime: Date }>;
  export function mkdir(path: string, options?: { recursive?: boolean }): Promise<string | undefined>;
}

declare module 'node:http' {
  export interface IncomingMessage extends AsyncIterable<Uint8Array> {
    readonly method?: string;
    readonly url?: string;
    readonly headers: Record<string, string | string[] | undefined>;
    readonly socket: { readonly remoteAddress?: string };
  }
  export interface ServerResponse {
    readonly writableEnded: boolean;
    writeHead(status: number, headers?: Record<string, string>): ServerResponse;
    end(data?: Uint8Array | string): void;
    setHeader(name: string, value: string): void;
  }
  export interface Server {
    listen(port: number, host: string, listener: () => void): this;
    once(event: 'error', listener: (err: Error) => void): this;
    close(callback?: (err?: Error) => void): this;
    closeAllConnections(): void;
    address(): { port: number; address: string; family: string } | string | null;
  }
  export function createServer(listener: (req: IncomingMessage, res: ServerResponse) => void): Server;
}

declare module 'node:timers' {
  export interface Timer {
    unref(): this;
  }
  export function setInterval(callback: () => void, ms: number): Timer;
  export function clearInterval(timer: Timer | undefined): void;
}

declare module 'node:url' {
  export function fileURLToPath(url: string | URL): string;
}

declare module 'node:process' {
  const process: {
    readonly env: Record<string, string | undefined>;
    on(event: 'SIGINT' | 'SIGTERM', listener: () => void): unknown;
    exitCode: number | undefined;
  };
  export default process;
}

interface ImportMeta {
  readonly url: string;
}
