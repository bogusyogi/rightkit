import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { EventEmitter } from 'node:events';

export class AgentRpcError extends Error {
  constructor(code, message) {
    super(`${code}: ${message}`);
    this.name = 'AgentRpcError';
    this.code = code;
    this.rpcMessage = message;
  }
}

export class AgentRpc extends EventEmitter {
  constructor({ binary, name = 'agent', args = [], cwd, env, approvals = true, approvalTimeoutSecs, onApproval } = {}) {
    super();
    if (!binary) throw new TypeError('AgentRpc needs the path or name of the binary to run');
    this.label = name;
    this.approvals = Boolean(approvals);
    this.onApproval = onApproval;
    this.nextId = 1;
    this.pending = new Map();
    this.exited = false;
    this.timedOutClosing = false;
    this._closingPromise = null;
    const argv = [
      'rpc',
      ...(approvalTimeoutSecs ? ['--approval-timeout-secs', String(approvalTimeoutSecs)] : []),
      ...args,
    ];
    this.child = spawn(binary, argv, { cwd, env, stdio: ['pipe', 'pipe', 'inherit'], windowsHide: true });
    this.exitPromise = new Promise((resolve) => {
      this.child.on('exit', (code) => {
        this.exited = true;
        this.failAll(new AgentRpcError(-32000, `the ${this.label} rpc process exited`));
        resolve(code);
      });
      this.child.on('error', (err) => {
        this.exited = true;
        this.failAll(new AgentRpcError(-32603, `cannot start ${this.label}: ${err.message}`));
        resolve(1);
      });
    });
    this.child.stdin.on('error', () => {});
    createInterface({ input: this.child.stdout }).on('line', (line) => this.route(line));
  }

  failAll(error) {
    for (const { reject } of this.pending.values()) reject(error);
    this.pending.clear();
  }

  route(line) {
    if (!line.trim()) return;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    if (message.method === undefined) {
      const slot = this.pending.get(message.id);
      if (!slot) return;
      this.pending.delete(message.id);
      if (message.error) slot.reject(new AgentRpcError(message.error.code, message.error.message));
      else slot.resolve(message.result);
      return;
    }
    const params = message.params ?? {};
    if (message.method === 'event') this.emit('event', params);
    else if (message.method === 'approval/request') {
      this.emit('approval-request', params);
      this.answerApproval(params);
    } else if (message.method === 'approval/expired') this.emit('approval-expired', params);
  }

  async answerApproval(request) {
    let decision = false;
    if (this.onApproval) {
      try {
        decision = await this.onApproval(request);
      } catch {
        decision = false;
      }
    }
    const object = decision !== null && typeof decision === 'object';
    const approved = object ? Boolean(decision.approved) : Boolean(decision);
    const params = { toolCallId: request.toolCallId, approved };
    if (approved && object && (decision.remember === 'session' || decision.remember === 'project')) {
      params.remember = decision.remember;
    }
    try {
      await this.request('approval/respond', params);
    } catch (error) {
      if (!this.exited) this.emit('approval-respond-failed', { toolCallId: request.toolCallId, error });
    }
  }

  request(method, params) {
    if (this.exited || this.timedOutClosing) {
      return Promise.reject(new AgentRpcError(-32000, `the ${this.label} rpc process exited`));
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      const record = { jsonrpc: '2.0', id, method };
      if (params !== undefined) record.params = params;
      try {
        this.child.stdin.write(`${JSON.stringify(record)}\n`, (err) => {
          if (err && this.pending.delete(id)) {
            reject(new AgentRpcError(-32000, `the ${this.label} rpc process is not accepting input`));
          }
        });
      } catch {
        if (this.pending.delete(id)) {
          reject(new AgentRpcError(-32000, `the ${this.label} rpc process is not accepting input`));
        }
      }
    });
  }

  initialize() {
    return this.request('initialize', { capabilities: { approvals: this.approvals } });
  }

  prompt(text) {
    return this.request('prompt', { text });
  }

  abort() {
    return this.request('abort');
  }

  ping() {
    return this.request('ping');
  }

  shutdown() {
    return this.request('shutdown');
  }

  close(options = {}) {
    if (this.exited) return this.exitPromise;
    if (this._closingPromise) return this._closingPromise;
    const rawTimeout = typeof options === 'number' ? options : options?.timeoutMs;
    const timeoutMs = rawTimeout === undefined ? 10000 : Math.max(0, Number(rawTimeout));
    this._closingPromise = (async () => {
      const timeoutError = () =>
        new AgentRpcError(-32001, `timed out shutting down ${this.label} rpc process`);
      const forceKill = () => {
        this.timedOutClosing = true;
        try {
          this.child.stdin?.destroy();
        } catch {}
        try {
          this.child.kill('SIGKILL');
        } catch {}
        this.failAll(timeoutError());
      };
      const timer = setTimeout(forceKill, timeoutMs);
      try {
        if (!this.exited) {
          try {
            await this.shutdown();
          } catch (error) {
            if (!this.exited) this.emit('shutdown-failed', error);
          }
        }
        return await this.exitPromise;
      } finally {
        clearTimeout(timer);
        if (this.timedOutClosing) this.failAll(timeoutError());
      }
    })();
    return this._closingPromise;
  }
}
