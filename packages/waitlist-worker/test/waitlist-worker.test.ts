import { describe, expect, it, vi } from "vitest";
import {
  confirmationIdempotencyKey,
  createWaitlistWorker,
  handleWaitlistCoordinatorRequest,
  hashIp,
  isValidEmail,
  type KvStore,
  type WaitlistCoordinatorNamespace,
  type WaitlistDurableStorage,
} from "../src/index.js";

function memoryKv(): KvStore & { data: Map<string, string> } {
  const data = new Map<string, string>();
  return {
    data,
    async get(key) {
      return data.get(key) ?? null;
    },
    async put(key, value) {
      data.set(key, value);
    },
  };
}

const ctx = () => {
  const pending: Promise<unknown>[] = [];
  return { pending, waitUntil: (p: Promise<unknown>) => void pending.push(p) };
};

const post = (body: unknown, origin = "https://example.com") =>
  new Request("https://api.example.com/waitlist", {
    method: "POST",
    headers: { Origin: origin, "Content-Type": "application/json", "CF-Connecting-IP": "203.0.113.7" },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });

describe("waitlist worker", () => {
  it("validates email addresses", () => {
    expect(isValidEmail("a@b.co")).toBe(true);
    expect(isValidEmail("nope")).toBe(false);
    expect(isValidEmail(42)).toBe(false);
  });

  it("stores a new signup, dedupes, and merges detail fields", async () => {
    const worker = createWaitlistWorker({
      allowedOrigins: ["https://example.com"],
      detailFields: [{ name: "current_tool", maxLength: 5 }],
    });
    const env = { WAITLIST: memoryKv(), RATELIMIT: memoryKv() };
    const first = await worker.fetch(post({ email: " Reader@Example.com ", source: "footer" }), env, ctx());
    expect(await first.json()).toEqual({ ok: true });
    expect(first.headers.get("Access-Control-Allow-Origin")).toBe("https://example.com");
    const stored = JSON.parse(env.WAITLIST.data.get("reader@example.com") ?? "{}");
    expect(stored.source).toBe("footer");
    expect(stored.ip_hash).toMatch(/^[0-9a-f]{16}$/);

    const dup = await worker.fetch(post({ email: "reader@example.com" }), env, ctx());
    expect(await dup.json()).toEqual({ ok: true, already_subscribed: true });

    const upd = await worker.fetch(post({ email: "reader@example.com", current_tool: "abcdefgh" }), env, ctx());
    expect(await upd.json()).toEqual({ ok: true, already_subscribed: true, updated: true });
    expect(JSON.parse(env.WAITLIST.data.get("reader@example.com") ?? "{}").current_tool).toBe("abcde");
  });

  it("rejects bad input, other methods, and rate-limits per IP", async () => {
    const worker = createWaitlistWorker({ allowedOrigins: ["https://example.com"], rateLimitPerHour: 2 });
    const env = { WAITLIST: memoryKv(), RATELIMIT: memoryKv() };
    expect((await worker.fetch(post("{not json"), env, ctx())).status).toBe(400);
    expect((await worker.fetch(post({ email: "x" }), env, ctx())).status).toBe(400);
    expect((await worker.fetch(post({ email: "y@example.com" }), env, ctx())).status).toBe(429);
    const get = new Request("https://api.example.com/waitlist", { method: "GET" });
    expect((await worker.fetch(get, { WAITLIST: memoryKv() }, ctx())).status).toBe(405);
  });

  it("echoes the first allowed origin for others, and allows localhost only in dev", async () => {
    const worker = createWaitlistWorker({ allowedOrigins: ["https://example.com"] });
    const env = { WAITLIST: memoryKv() };
    const other = await worker.fetch(post({ email: "a@b.co" }, "http://localhost:3000"), env, ctx());
    expect(other.headers.get("Access-Control-Allow-Origin")).toBe("https://example.com");
    const dev = await worker.fetch(post({ email: "c@b.co" }, "http://localhost:3000"), { ...env, CF_DEV: "1" }, ctx());
    expect(dev.headers.get("Access-Control-Allow-Origin")).toBe("http://localhost:3000");
  });

  it("sends the confirmation email only when configured with a key", async () => {
    const fetchMock = vi.fn(async () => new Response("{}", { status: 200 }));
    const worker = createWaitlistWorker({
      allowedOrigins: ["https://example.com"],
      email: { from: "Product <hello@example.com>", subject: "You're in", text: "t", html: "<p>h</p>" },
      fetch: fetchMock as unknown as typeof fetch,
    });
    const c1 = ctx();
    await worker.fetch(post({ email: "a@b.co" }), { WAITLIST: memoryKv() }, c1);
    await Promise.all(c1.pending);
    expect(fetchMock).not.toHaveBeenCalled();
    const c2 = ctx();
    await worker.fetch(post({ email: "a@b.co" }), { WAITLIST: memoryKv(), RESEND_API_KEY: "k" }, c2);
    await Promise.all(c2.pending);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("hashes IPs with and without a secret", async () => {
    expect(await hashIp("1.2.3.4")).not.toBe(await hashIp("1.2.3.4", "s"));
  });

  it("serializes simultaneous first signups and disjoint updates on KV without losing details or sending duplicate mail", async () => {
    const delayedKv = (): KvStore & { data: Map<string, string> } => {
      const data = new Map<string, string>();
      const tick = () => new Promise<void>((r) => setTimeout(r, 10));
      return {
        data,
        async get(key) {
          await tick();
          return data.get(key) ?? null;
        },
        async put(key, value) {
          await tick();
          data.set(key, value);
        },
      };
    };

    const fetchCalls: { headers: Record<string, string> }[] = [];
    const fetchMock = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      fetchCalls.push({ headers: (init?.headers ?? {}) as Record<string, string> });
      return new Response("{}", { status: 200 });
    });

    const worker = createWaitlistWorker({
      allowedOrigins: ["https://example.com"],
      detailFields: [
        { name: "current_tool", maxLength: 40 },
        { name: "team_size", maxLength: 20 },
      ],
      email: { from: "Product <hello@example.com>", subject: "You're in", text: "t", html: "<p>h</p>" },
      fetch: fetchMock as unknown as typeof fetch,
    });
    const env = { WAITLIST: delayedKv(), RESEND_API_KEY: "resend-key" };
    const c = ctx();

    // Simultaneous first signups with disjoint detail fields.
    const [r1, r2] = await Promise.all([
      worker.fetch(post({ email: "Race@Example.com", current_tool: "1password" }), env, c),
      worker.fetch(post({ email: "race@example.com", team_size: "12" }), env, c),
    ]);
    await Promise.all(c.pending);

    const bodies = [await r1.json(), await r2.json()];
    expect(bodies.filter((b) => !b.already_subscribed)).toHaveLength(1);
    expect(bodies.filter((b) => b.already_subscribed && b.updated)).toHaveLength(1);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchCalls[0]?.headers["Idempotency-Key"]).toBe(await confirmationIdempotencyKey("race@example.com"));

    const stored = JSON.parse(env.WAITLIST.data.get("race@example.com") ?? "{}");
    expect(stored.current_tool).toBe("1password");
    expect(stored.team_size).toBe("12");

    // Simultaneous disjoint updates on an already-subscribed address keep both fields.
    const c2 = ctx();
    const [u1, u2] = await Promise.all([
      worker.fetch(post({ email: "race@example.com", current_tool: "bitwarden" }), env, c2),
      worker.fetch(post({ email: "race@example.com", team_size: "25" }), env, c2),
    ]);
    await Promise.all(c2.pending);
    expect(await u1.json()).toEqual({ ok: true, already_subscribed: true, updated: true });
    expect(await u2.json()).toEqual({ ok: true, already_subscribed: true, updated: true });
    expect(fetchMock).toHaveBeenCalledTimes(1);

    const updated = JSON.parse(env.WAITLIST.data.get("race@example.com") ?? "{}");
    expect(updated.current_tool).toBe("bitwarden");
    expect(updated.team_size).toBe("25");
  });

  it("coordinates simultaneous signups and disjoint updates atomically through WAITLIST_COORDINATOR", async () => {
    const mirrorKv = memoryKv();
    const storages = new Map<string, WaitlistDurableStorage>();
    const queues = new Map<string, Promise<unknown>>();
    const coordinator: WaitlistCoordinatorNamespace = {
      idFromName: (name) => name,
      get(id) {
        const name = String(id);
        let storage = storages.get(name);
        if (!storage) {
          const map = new Map<string, unknown>();
          const tick = () => new Promise<void>((r) => setTimeout(r, 10));
          storage = {
            async get<T>(k: string) {
              await tick();
              return map.get(k) as T | undefined;
            },
            async put<T>(k: string, v: T) {
              await tick();
              map.set(k, v);
            },
            async transaction<T>(fn: (txn: Pick<WaitlistDurableStorage, "get" | "put">) => Promise<T>) {
              const prev = queues.get(name) ?? Promise.resolve();
              const next = prev.then(() => fn(storage!), () => fn(storage!));
              queues.set(name, next.then(() => undefined, () => undefined));
              return next;
            },
          };
          storages.set(name, storage);
        }
        return {
          fetch: (input, init) => handleWaitlistCoordinatorRequest(storage!, new Request(input, init), mirrorKv),
        };
      },
    };

    const fetchMock = vi.fn(async () => new Response("{}", { status: 200 }));
    const worker = createWaitlistWorker({
      allowedOrigins: ["https://example.com"],
      detailFields: [
        { name: "current_tool", maxLength: 40 },
        { name: "team_size", maxLength: 20 },
      ],
      email: { from: "Product <hello@example.com>", subject: "You're in", text: "t", html: "<p>h</p>" },
      fetch: fetchMock as unknown as typeof fetch,
    });
    const env = { WAITLIST: mirrorKv, WAITLIST_COORDINATOR: coordinator, RESEND_API_KEY: "resend-key" };
    const c = ctx();

    const [r1, r2] = await Promise.all([
      worker.fetch(post({ email: "DO@Example.com", current_tool: "keepass" }), env, c),
      worker.fetch(post({ email: "do@example.com", team_size: "50" }), env, c),
    ]);
    await Promise.all(c.pending);

    const bodies = [await r1.json(), await r2.json()];
    expect(bodies.filter((b) => !b.already_subscribed)).toHaveLength(1);
    expect(bodies.filter((b) => b.already_subscribed && b.updated)).toHaveLength(1);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    const stored = JSON.parse(mirrorKv.data.get("do@example.com") ?? "{}");
    expect(stored.current_tool).toBe("keepass");
    expect(stored.team_size).toBe("50");
  });
});
