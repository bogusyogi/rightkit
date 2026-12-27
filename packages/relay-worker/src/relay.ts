import { DurableObject } from "cloudflare:workers";
import { type Change, owners, readSignedChanges } from "./access";
import type { Env } from "./index";
import {
  Frame,
  KEY_BYTES,
  MAX_FRAME_BYTES,
  Status,
  type Version,
  challengeMessage,
  denial,
  frame,
  hex,
  pickVersion,
  readClientAuth,
  unhex,
  verify,
} from "./protocol";

const MAX_SOCKETS = 256;
const MAX_WAITING = 32;
const SIGN_IN_MS = 10_000;
const CHECK_MS = 60_000;
const SAVE_BYTES = 16 * 1024 * 1024;
const RATE_BYTES_PER_MS = 16 * 1024;
const BURST_BYTES = 32 * 1024 * 1024;
const CLOSE_POLICY = 1008;

interface Seat {
  version: Version;
  since: number;
  challenge: string | null;
  id: string | null;
}

interface Bucket {
  left: number;
  at: number;
  told: boolean;
}

function month(now: number): string {
  return new Date(now).toISOString().slice(0, 7);
}

export class Relay extends DurableObject<Env> {
  private readonly owners: Set<string>;
  private readonly active = new Map<string, WebSocket>();
  private readonly sentTo = new Map<string, Set<string>>();
  private readonly buckets = new WeakMap<WebSocket, Bucket>();
  private usedMonth: string;
  private used = 0;
  private unsaved = 0;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.owners = owners(env.OWNERS);
    const sql = ctx.storage.sql;
    sql.exec("CREATE TABLE IF NOT EXISTS access (id TEXT PRIMARY KEY, at INTEGER NOT NULL, until INTEGER, allowed INTEGER NOT NULL)");
    sql.exec("CREATE TABLE IF NOT EXISTS usage (month TEXT PRIMARY KEY, bytes INTEGER NOT NULL)");
    this.usedMonth = month(Date.now());
    this.used = this.savedUse(this.usedMonth);
    const seated = ctx
      .getWebSockets()
      .map((socket) => ({ socket, seat: socket.deserializeAttachment() as Seat }))
      .sort((a, b) => a.seat.since - b.seat.since);
    for (const { socket, seat } of seated) if (seat.id) this.active.set(seat.id, socket);
  }

  private savedUse(name: string): number {
    const row = this.ctx.storage.sql.exec<{ bytes: number }>("SELECT bytes FROM usage WHERE month = ?", name).toArray()[0];
    return row?.bytes ?? 0;
  }

  private allows(id: string, now: number): boolean {
    if (this.owners.has(id)) return true;
    const row = this.ctx.storage.sql
      .exec<{ until: number | null; allowed: number }>("SELECT until, allowed FROM access WHERE id = ?", id)
      .toArray()[0];
    return row !== undefined && row.allowed === 1 && (row.until === null || row.until > now);
  }

  override async fetch(request: Request): Promise<Response> {
    if (request.method === "POST") return this.change(request);
    const version = pickVersion(request.headers.get("sec-websocket-protocol"));
    if (!version) return new Response("unsupported relay protocol", { status: 400 });
    const sockets = this.ctx.getWebSockets();
    const waiting = sockets.filter((socket) => (socket.deserializeAttachment() as Seat).id === null).length;
    if (sockets.length >= MAX_SOCKETS || waiting >= MAX_WAITING) return new Response("busy", { status: 503 });
    const { 0: client, 1: server } = new WebSocketPair();
    const challenge = crypto.getRandomValues(new Uint8Array(16));
    const seat: Seat = { version, since: Date.now(), challenge: hex(challenge), id: null };
    this.ctx.acceptWebSocket(server);
    server.serializeAttachment(seat);
    server.send(frame(Frame.serverChallenge, challenge));
    await this.wake(SIGN_IN_MS);
    return new Response(null, { status: 101, webSocket: client, headers: { "sec-websocket-protocol": version } });
  }

  private async wake(after: number): Promise<void> {
    const at = Date.now() + after;
    const set = await this.ctx.storage.getAlarm();
    if (set === null || set > at) await this.ctx.storage.setAlarm(at);
  }

  private async change(request: Request): Promise<Response> {
    const changes = await readSignedChanges(request, this.owners, Date.now());
    if (changes instanceof Response) return changes;
    this.ctx.storage.transactionSync(() => {
      for (const one of changes) this.apply(one);
    });
    const now = Date.now();
    let closed = 0;
    for (const socket of this.ctx.getWebSockets()) closed += this.closeIfRefused(socket, now) ? 1 : 0;
    return Response.json({ applied: changes.length, closed });
  }

  private apply(one: Change): void {
    this.ctx.storage.sql.exec(
      `INSERT INTO access (id, at, until, allowed) VALUES (?1, ?2, ?3, ?4)
       ON CONFLICT(id) DO UPDATE SET at = ?2, until = ?3, allowed = ?4
       WHERE ?2 > at OR (?2 = at AND ?4 < allowed)`,
      one.id,
      one.at,
      one.until,
      one.allowed ? 1 : 0,
    );
  }

  private closeIfRefused(socket: WebSocket, now: number): boolean {
    const seat = socket.deserializeAttachment() as Seat;
    const late = seat.id === null && now - seat.since >= SIGN_IN_MS;
    const refused = seat.id !== null && !this.allows(seat.id, now);
    if (!late && !refused) return false;
    socket.close(CLOSE_POLICY, late ? "sign-in timed out" : "access removed");
    this.leave(socket);
    return true;
  }

  override async alarm(): Promise<void> {
    const now = Date.now();
    this.save();
    this.ctx.storage.sql.exec("DELETE FROM access WHERE until IS NOT NULL AND until < ?", now - 30 * 86_400_000);
    for (const socket of this.ctx.getWebSockets()) this.closeIfRefused(socket, now);
    const open = this.ctx.getWebSockets().map((socket) => socket.deserializeAttachment() as Seat);
    if (open.length > 0) await this.wake(open.some((seat) => seat.id === null) ? SIGN_IN_MS : CHECK_MS);
  }

  override async webSocketMessage(socket: WebSocket, data: ArrayBuffer | string): Promise<void> {
    if (typeof data === "string" || data.byteLength === 0 || data.byteLength > MAX_FRAME_BYTES) {
      socket.close(CLOSE_POLICY, "invalid frame");
      return;
    }
    const bytes = new Uint8Array(data);
    const seat = socket.deserializeAttachment() as Seat;
    if (seat.id === null) return this.signIn(socket, seat, bytes);
    switch (bytes[0]) {
      case Frame.clientDatagram:
      case Frame.clientDatagramBatch:
        return this.forward(socket, seat.id, bytes);
      case Frame.ping:
        if (bytes.length === 9) socket.send(frame(Frame.pong, bytes.subarray(1)));
        return;
      case Frame.pong:
        return;
      default:
        socket.close(CLOSE_POLICY, "invalid frame");
    }
  }

  private async signIn(socket: WebSocket, seat: Seat, bytes: Uint8Array): Promise<void> {
    const auth = readClientAuth(bytes);
    const challenge = seat.challenge === null ? null : unhex(seat.challenge, 16);
    socket.serializeAttachment({ ...seat, challenge: null });
    const proven = auth && challenge && (await verify(auth.key, auth.signature, challengeMessage(challenge)));
    if (!proven) return this.deny(socket, "signature invalid");
    const id = hex(auth.key);
    if (!this.allows(id, Date.now())) return this.deny(socket, "not authorized");
    const before = this.active.get(id);
    socket.serializeAttachment({ ...seat, challenge: null, id });
    this.active.set(id, socket);
    if (before && before !== socket) this.tell(before, Status.sameEndpointConnected);
    socket.send(frame(Frame.serverConfirmsAuth));
  }

  private deny(socket: WebSocket, reason: string): void {
    socket.send(denial(reason));
    socket.close(CLOSE_POLICY, reason);
  }

  private tell(socket: WebSocket, status: number): void {
    const seat = socket.deserializeAttachment() as Seat;
    if (seat.version === "iroh-relay-v2") this.push(socket, frame(Frame.status, Uint8Array.of(status)));
  }

  private push(socket: WebSocket, bytes: Uint8Array): boolean {
    try {
      socket.send(bytes);
      return true;
    } catch {
      return false;
    }
  }

  private forward(socket: WebSocket, from: string, bytes: Uint8Array): void {
    const header = 1 + KEY_BYTES + (bytes[0] === Frame.clientDatagramBatch ? 3 : 1);
    if (bytes.length < header) {
      socket.close(CLOSE_POLICY, "invalid frame");
      return;
    }
    const to = hex(bytes.subarray(1, 1 + KEY_BYTES));
    const target = this.active.get(to);
    if (!target || !this.spend(socket, bytes.length)) return;
    const source = unhex(from, KEY_BYTES);
    if (!source) return;
    bytes[0] = bytes[0] === Frame.clientDatagramBatch ? Frame.relayDatagramBatch : Frame.relayDatagram;
    bytes.set(source, 1);
    if (!this.push(target, bytes)) return;
    const peers = this.sentTo.get(from);
    if (peers) peers.add(to);
    else this.sentTo.set(from, new Set([to]));
  }

  private spend(socket: WebSocket, size: number): boolean {
    const now = Date.now();
    const bucket = this.buckets.get(socket) ?? { left: BURST_BYTES, at: now, told: false };
    bucket.left = Math.min(BURST_BYTES, bucket.left + (now - bucket.at) * RATE_BYTES_PER_MS);
    bucket.at = now;
    this.buckets.set(socket, bucket);
    const name = month(now);
    if (name !== this.usedMonth) {
      this.save();
      this.usedMonth = name;
      this.used = this.savedUse(name);
    }
    const limit = Number(this.env.MONTHLY_GB) * 1e9;
    const refused = bucket.left < size || !(this.used + size <= limit);
    if (refused) {
      if (!bucket.told) this.tell(socket, Status.rateLimited);
      bucket.told = true;
      return false;
    }
    bucket.left -= size;
    this.used += size;
    this.unsaved += size;
    if (this.unsaved >= SAVE_BYTES) this.save();
    return true;
  }

  private save(): void {
    if (this.unsaved === 0) return;
    this.ctx.storage.sql.exec(
      "INSERT INTO usage (month, bytes) VALUES (?1, ?2) ON CONFLICT(month) DO UPDATE SET bytes = ?2",
      this.usedMonth,
      this.used,
    );
    this.unsaved = 0;
  }

  override async webSocketClose(socket: WebSocket): Promise<void> {
    this.leave(socket);
  }

  override async webSocketError(socket: WebSocket): Promise<void> {
    this.leave(socket);
  }

  private leave(socket: WebSocket): void {
    const { id } = socket.deserializeAttachment() as Seat;
    if (id === null || this.active.get(id) !== socket) return;
    const next = this.ctx
      .getWebSockets()
      .filter((other) => other !== socket && other.readyState === WebSocket.READY_STATE_OPEN)
      .map((other) => ({ other, seat: other.deserializeAttachment() as Seat }))
      .filter(({ seat }) => seat.id === id)
      .sort((a, b) => b.seat.since - a.seat.since)[0];
    if (next) {
      this.active.set(id, next.other);
      this.tell(next.other, Status.healthy);
      return;
    }
    this.active.delete(id);
    const key = unhex(id, KEY_BYTES);
    if (key) {
      for (const peer of this.sentTo.get(id) ?? []) {
        const there = this.active.get(peer);
        if (there) this.push(there, frame(Frame.endpointGone, key));
      }
    }
    this.sentTo.delete(id);
  }
}
