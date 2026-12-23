import { spawn } from "node:child_process";
import { createWriteStream, openSync, closeSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

const READ_MS = 10_000;
const WAIT_MS = 30_000;

class Child {
  constructor(request, folder, number) {
    const label = (request.label ?? "child").replace(/[^A-Za-z0-9_-]/g, "-").slice(0, 32);
    this.stdoutLog = join(folder, `spawn-${label}-${number}.stdout.log`);
    this.stderrLog = join(folder, `spawn-${label}-${number}.stderr.log`);
    const errors = openSync(this.stderrLog, "w");
    this.process = spawn(request.program, request.args ?? [], {
      cwd: request.cwd,
      env: { ...process.env, ...request.env },
      stdio: [request.stdin ? "pipe" : "ignore", "pipe", errors],
      windowsHide: true,
    });
    closeSync(errors);
    this.pending = Buffer.alloc(0);
    this.eof = false;
    this.wake = () => {};
    const log = createWriteStream(this.stdoutLog);
    this.process.stdout.on("data", (chunk) => {
      log.write(chunk);
      this.pending = Buffer.concat([this.pending, chunk]);
      this.wake();
    });
    this.process.stdout.on("end", () => {
      log.end();
      this.eof = true;
      this.wake();
    });
    this.process.on("exit", (code) => {
      this.exited = { exited: true, code };
      this.wake();
    });
    this.process.stdin?.on("error", () => {});
    this.started = new Promise((resolve, reject) => {
      this.process.once("spawn", resolve);
      this.process.once("error", reject);
    });
  }

  async until(ms, ready) {
    const deadline = Date.now() + ms;
    for (;;) {
      const found = ready();
      const left = deadline - Date.now();
      if (found !== undefined || left <= 0) return found;
      await new Promise((resolve) => {
        const timer = setTimeout(resolve, left);
        this.wake = () => {
          clearTimeout(timer);
          resolve();
        };
      });
    }
  }

  take(length, eof) {
    const text = this.pending.subarray(0, length).toString("utf8");
    this.pending = this.pending.subarray(length);
    return { text, eof, timed_out: false };
  }

  async read({ until = "line", timeout_ms = READ_MS }) {
    const ready = {
      line: () => {
        const end = this.pending.indexOf(10);
        if (end >= 0) return this.take(end + 1, false);
        return this.eof ? this.take(this.pending.length, true) : undefined;
      },
      any: () => (this.pending.length || this.eof ? this.take(this.pending.length, this.eof) : undefined),
      eof: () => (this.eof ? this.take(this.pending.length, true) : undefined),
    }[until];
    if (!ready) throw new Error(`cannot read until ${until}`);
    const found = await this.until(timeout_ms, ready);
    if (found) return found;
    if (until === "eof") throw new Error(`the output did not end in ${timeout_ms} ms`);
    return { text: "", eof: false, timed_out: true };
  }

  async wait({ timeout_ms = WAIT_MS }) {
    return (await this.until(timeout_ms, () => this.exited)) ?? { exited: false };
  }

  async kill() {
    if (!this.exited) this.process.kill("SIGKILL");
    return this.wait({ timeout_ms: READ_MS });
  }
}

export class StepsHost {
  constructor(program, folder) {
    this.folder = folder;
    this.children = new Map();
    this.next = 0;
    this.process = spawn(program, [], { stdio: ["pipe", "pipe", "inherit"], windowsHide: true });
    this.process.on("error", (error) => (this.failed = error));
    this.lines = createInterface({ input: this.process.stdout })[Symbol.asyncIterator]();
  }

  send(message) {
    this.process.stdin.write(`${JSON.stringify(message)}\n`);
  }

  async frame() {
    const { value, done } = await this.lines.next();
    if (done) throw new Error(`the step program ended${this.failed ? `: ${this.failed.message}` : ""}`);
    return JSON.parse(value);
  }

  async open() {
    this.send({ type: "hello", protocol: 1 });
    const hello = await this.frame();
    if (hello.type !== "hello" || hello.protocol !== 1) throw new Error("the step program speaks another protocol");
    this.kinds = new Set(hello.kinds);
  }

  async spawned(request) {
    if (request.op === "start") {
      const number = ++this.next;
      const child = new Child(request, this.folder, number);
      await child.started;
      this.children.set(`c${number}`, child);
      return { child: `c${number}`, pid: child.process.pid, stdout_log: child.stdoutLog, stderr_log: child.stderrLog };
    }
    const child = this.children.get(request.child);
    if (!child) throw new Error(`no spawned child ${request.child}`);
    switch (request.op) {
      case "write":
        child.process.stdin.write(request.data);
        return { written: Buffer.byteLength(request.data) };
      case "close_stdin":
        child.process.stdin.end();
        return { closed: true };
      case "pid":
        return { pid: child.process.pid };
      case "read":
      case "wait":
      case "kill":
        return child[request.op](request);
      default:
        throw new Error(`unknown spawn operation ${request.op}`);
    }
  }

  async run(kind, params) {
    const id = `s${++this.next}`;
    this.send({ type: "step", id, kind, params });
    for (;;) {
      const message = await this.frame();
      if (message.type === "spawn") {
        const answer = { type: "spawn_result", id: message.id };
        try {
          answer.value = await this.spawned(message);
        } catch (error) {
          answer.error = error.message;
        }
        this.send(answer);
      } else if (message.id === id) {
        if (message.type === "error") throw new Error(message.message);
        return message.value;
      } else throw new Error(`unexpected ${message.type} from the step program`);
    }
  }

  async close() {
    for (const child of this.children.values()) await child.kill();
    this.process.stdin.end();
  }
}
