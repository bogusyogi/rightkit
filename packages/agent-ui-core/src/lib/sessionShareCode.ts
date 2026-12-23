export interface SessionShareNode {
  id: string;
  label: string;
  category: string;
  status: SessionShareStatus;
  model?: string | null;
  timestamp?: number | null;
}

export type SessionShareStatus = "idle" | "running" | "needs-input" | "failed" | "background" | "unread";

export interface SessionShareEdge {
  source: string;
  target: string;
}

export interface SessionShareGraph {
  nodes: SessionShareNode[];
  edges: SessionShareEdge[];
  clusters: Array<{ category: string; count: number }>;
  stats: Record<string, number>;
}

const VERSION = 1;
const PREFIX = "CRS";
const MAX_LABEL = 96;
const MAX_MODEL = 96;
const REC_BITS = 12;
const REC_MAX = (1 << REC_BITS) - 1;

const STATUSES = ["idle", "running", "needs-input", "failed", "background", "unread"] as const;

type Bit = 0 | 1;

const trim = (value: string, max = MAX_LABEL): string =>
  value.length > max ? value.slice(0, max) : value;

const finiteTs = (value?: number | null): number | null =>
  typeof value === "number" && Number.isFinite(value) ? Math.max(0, Math.round(value)) : null;

class BitWriter {
  private bits: number[] = [];

  bit(value: Bit | boolean): void {
    this.bits.push(value ? 1 : 0);
  }

  uint(value: number, width: number): void {
    let next = value >>> 0;
    for (let index = 0; index < width; index += 1) {
      this.bits.push(next & 1);
      next >>>= 1;
    }
  }

  varint(value: number): void {
    let next = Math.max(0, Math.floor(value));
    do {
      const group = next & 0x7f;
      next = Math.floor(next / 128);
      this.bit(next > 0);
      this.uint(group, 7);
    } while (next > 0);
  }

  str(value: string): void {
    const bytes = new TextEncoder().encode(value);
    this.varint(bytes.length);
    for (const byte of bytes) this.uint(byte, 8);
  }

  bytes(): Uint8Array {
    const output = new Uint8Array(Math.ceil(this.bits.length / 8));
    for (let index = 0; index < this.bits.length; index += 1) {
      if (this.bits[index]) output[index >> 3] |= 1 << (index & 7);
    }
    return output;
  }
}

class BitReader {
  private position = 0;

  constructor(private readonly bytes: Uint8Array) {}

  bit(): number {
    if (this.position >= this.bytes.length * 8) throw new RangeError("share code truncated");
    const index = this.position++;
    return (this.bytes[index >> 3] >> (index & 7)) & 1;
  }

  uint(width: number): number {
    let value = 0;
    for (let index = 0; index < width; index += 1) value |= this.bit() << index;
    return value >>> 0;
  }

  varint(): number {
    let value = 0;
    let shift = 0;
    for (;;) {
      const continued = this.bit();
      value += this.uint(7) * 2 ** shift;
      shift += 7;
      if (!continued) return value;
      if (shift > 35) throw new RangeError("share code integer is too large");
    }
  }

  str(): string {
    const length = this.varint();
    if (length > 1_000_000) throw new RangeError("share code string is too large");
    const bytes = new Uint8Array(length);
    for (let index = 0; index < length; index += 1) bytes[index] = this.uint(8);
    return new TextDecoder().decode(bytes);
  }
}

const MAX_INFLATED_BYTES = 4_000_000;

async function collect(stream: ReadableStream<Uint8Array>, limit: number): Promise<Uint8Array> {
  const reader = stream.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.length;
    if (total > limit) {
      await reader.cancel();
      throw new RangeError("share code is too large");
    }
    chunks.push(value);
  }
  const output = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    output.set(chunk, offset);
    offset += chunk.length;
  }
  return output;
}

async function through(
  bytes: Uint8Array,
  transform: CompressionStream | DecompressionStream,
  limit: number,
): Promise<Uint8Array> {
  const writer = transform.writable.getWriter();
  const written = writer.write(bytes as Uint8Array<ArrayBuffer>).then(() => writer.close());
  const [output] = await Promise.all([collect(transform.readable, limit), written]);
  return output;
}

function pack(bytes: Uint8Array): Promise<Uint8Array> {
  return through(bytes, new CompressionStream("deflate-raw"), Number.MAX_SAFE_INTEGER);
}

function unpack(bytes: Uint8Array): Promise<Uint8Array> {
  return through(bytes, new DecompressionStream("deflate-raw"), MAX_INFLATED_BYTES);
}

function checksum16(bytes: Uint8Array): number {
  let hash = 0x811c9dc5;
  for (const byte of bytes) {
    hash ^= byte;
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0) & 0xffff;
}

function toBase64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64Url(value: string): Uint8Array {
  if (!/^[A-Za-z0-9_-]+$/.test(value)) throw new Error("invalid base64url");
  const binary = atob(value.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (value.length % 4)) % 4));
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
  return bytes;
}

export class SessionShareCodeError extends Error {}

function indexBits(length: number): number {
  return length <= 1 ? 1 : Math.ceil(Math.log2(length));
}

function writeGraph(writer: BitWriter, graph: SessionShareGraph): void {
  const dictionary = new Map<string, number>();
  const strings: string[] = [];
  const stringId = (value: string): number => {
    const existing = dictionary.get(value);
    if (existing !== undefined) return existing;
    const id = strings.length;
    dictionary.set(value, id);
    strings.push(value);
    return id;
  };
  for (const node of graph.nodes) {
    stringId(trim(node.label));
    stringId(trim(node.category, 48));
    stringId(trim(node.model ?? "", MAX_MODEL));
  }
  const timestamps = graph.nodes.map((node) => finiteTs(node.timestamp)).filter((value): value is number => value !== null);
  const minimum = timestamps.length ? Math.min(...timestamps) : 0;
  const maximum = timestamps.length ? Math.max(...timestamps) : 0;
  const span = maximum - minimum;
  writer.varint(minimum);
  writer.varint(maximum);
  writer.varint(strings.length);
  for (const value of strings) writer.str(value);
  writer.varint(graph.nodes.length);
  for (const node of graph.nodes) {
    writer.varint(stringId(trim(node.label)));
    writer.varint(stringId(trim(node.category, 48)));
    writer.varint(stringId(trim(node.model ?? "", MAX_MODEL)));
    writer.uint(Math.max(0, STATUSES.indexOf(node.status)), 3);
    const timestamp = finiteTs(node.timestamp);
    writer.bit(timestamp !== null);
    if (timestamp !== null) writer.uint(span > 0 ? Math.round(((timestamp - minimum) / span) * REC_MAX) : 0, REC_BITS);
  }
  const order = new Map(graph.nodes.map((node, index) => [node.id, index]));
  const edges = graph.edges.filter((edge) => order.has(edge.source) && order.has(edge.target));
  const bits = indexBits(graph.nodes.length);
  writer.varint(edges.length);
  for (const edge of edges) {
    writer.uint(order.get(edge.source) as number, bits);
    writer.uint(order.get(edge.target) as number, bits);
  }
}

function readGraph(reader: BitReader): SessionShareGraph {
  const minimum = reader.varint();
  const maximum = reader.varint();
  const span = maximum - minimum;
  const dictionary: string[] = [];
  for (let index = 0, length = reader.varint(); index < length; index += 1) dictionary.push(reader.str());
  const nodes: SessionShareNode[] = [];
  const count = reader.varint();
  for (let index = 0; index < count; index += 1) {
    const label = dictionary[reader.varint()] ?? "";
    const category = dictionary[reader.varint()] ?? "";
    const model = dictionary[reader.varint()] ?? "";
    const status = STATUSES[reader.uint(3)] ?? "idle";
    const timestamp = reader.bit() ? minimum + (span > 0 ? Math.round((reader.uint(REC_BITS) / REC_MAX) * span) : 0) : null;
    nodes.push({ category, id: `session-${index}`, label, model: model || null, status, timestamp });
  }
  const bits = indexBits(nodes.length);
  const edges: SessionShareEdge[] = [];
  for (let index = 0, length = reader.varint(); index < length; index += 1) {
    const source = nodes[reader.uint(bits)];
    const target = nodes[reader.uint(bits)];
    if (source && target) edges.push({ source: source.id, target: target.id });
  }
  const clusterCounts = new Map<string, number>();
  for (const node of nodes) clusterCounts.set(node.category, (clusterCounts.get(node.category) ?? 0) + 1);
  const clusters = [...clusterCounts.entries()].map(([category, count]) => ({ category, count })).sort((a, b) => b.count - a.count);
  return { clusters, edges, nodes, stats: { imported: 1 } };
}

export async function encodeSessionShareCode(graph: SessionShareGraph): Promise<string> {
  const body = await pack(new BitWriterWithBody(graph).bytes());
  const frame = new BitWriter();
  frame.uint(VERSION, 8);
  frame.uint(checksum16(body), 16);
  const head = frame.bytes();
  const output = new Uint8Array(head.length + body.length);
  output.set(head);
  output.set(body, head.length);
  return PREFIX + toBase64Url(output);
}

class BitWriterWithBody extends BitWriter {
  constructor(graph: SessionShareGraph) {
    super();
    writeGraph(this, graph);
  }
}

export async function decodeSessionShareCode(code: string): Promise<SessionShareGraph> {
  const cleaned = code.replace(/\s+/g, "");
  const raw = cleaned.startsWith(PREFIX) ? cleaned.slice(PREFIX.length) : cleaned;
  try {
    const frame = fromBase64Url(raw);
    if (frame.length <= 3) throw new Error("code is too short");
    const header = new BitReader(frame.subarray(0, 3));
    const version = header.uint(8);
    const stored = header.uint(16);
    const body = frame.subarray(3);
    if (version !== VERSION) throw new Error(`code is version ${version}; this build reads version ${VERSION}`);
    if (checksum16(body) !== stored) throw new Error("checksum mismatch");
    return readGraph(new BitReader(await unpack(body)));
  } catch (error) {
    throw new SessionShareCodeError(error instanceof Error ? `Session share code is malformed: ${error.message}` : "Session share code is malformed.");
  }
}

export const encodeShareCode = encodeSessionShareCode;
export const decodeShareCode = decodeSessionShareCode;
export const ShareCodeError = SessionShareCodeError;
