import itertools
import json
import queue
import subprocess
import threading

__all__ = ["AgentRpc", "AgentRpcError"]


class AgentRpcError(Exception):

    def __init__(self, code, message):
        super().__init__("%s: %s" % (code, message))
        self.code = code
        self.message = message


class AgentRpc:
    def __init__(self, binary, args=(), cwd=None, env=None,
                 approvals=True, approval_timeout_secs=None, name="agent"):
        self._label = name
        self._approvals = bool(approvals)
        argv = [binary, "rpc"]
        if approval_timeout_secs:
            argv += ["--approval-timeout-secs", str(approval_timeout_secs)]
        argv += list(args)
        self._proc = subprocess.Popen(
            argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=None,
            cwd=cwd, env=env, text=True, bufsize=1, encoding="utf-8",
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        self._ids = itertools.count(1)
        self._pending = {}
        self._lock = threading.Lock()
        self._write_lock = threading.Lock()
        self._closed = False
        self._on_event = None
        self._on_approval = None
        self._on_expired = None
        self.events = []
        self.raw_lines = []
        self._reader = threading.Thread(target=self._read_loop, daemon=True)
        self._reader.start()

    def on_event(self, callback):
        self._on_event = callback

    def on_approval(self, callback):
        self._on_approval = callback

    def on_expired(self, callback):
        self._on_expired = callback

    def _send(self, record):
        line = json.dumps(record) + "\n"
        with self._write_lock:
            try:
                self._proc.stdin.write(line)
                self._proc.stdin.flush()
            except (BrokenPipeError, OSError, ValueError):
                raise AgentRpcError(-32000, "the %s rpc process is not accepting input" % self._label)

    def _read_loop(self):
        try:
            for line in self._proc.stdout:
                line = line.strip()
                if not line:
                    continue
                self.raw_lines.append(line)
                try:
                    message = json.loads(line)
                except ValueError:
                    continue
                self._route(message)
        finally:
            with self._lock:
                self._closed = True
                waiting = list(self._pending.values())
                self._pending.clear()
            for slot in waiting:
                slot.put({"error": {"code": -32000, "message": "the %s rpc process exited" % self._label}})

    def _route(self, message):
        method = message.get("method")
        if method is None:
            with self._lock:
                slot = self._pending.pop(message.get("id"), None)
            if slot is not None:
                slot.put(message)
            return
        params = message.get("params") or {}
        if method == "event":
            self.events.append(params)
            if self._on_event:
                self._safe(self._on_event, params)
        elif method == "approval/request":
            threading.Thread(target=self._answer_approval, args=(params,), daemon=True).start()
        elif method == "approval/expired":
            if self._on_expired:
                self._safe(self._on_expired, params)

    @staticmethod
    def _safe(callback, params):
        try:
            callback(params)
        except Exception:
            pass

    def _answer_approval(self, request):
        decision = False
        if self._on_approval:
            try:
                decision = self._on_approval(request)
            except Exception:
                decision = False
        if isinstance(decision, dict):
            approved = bool(decision.get("approved"))
            remember = decision.get("remember")
        else:
            approved = bool(decision)
            remember = None
        params = {"toolCallId": request.get("toolCallId"), "approved": approved}
        if approved and remember in ("session", "project"):
            params["remember"] = remember
        try:
            self.request("approval/respond", params)
        except AgentRpcError:
            pass

    def request(self, method, params=None, timeout=None):
        request_id = next(self._ids)
        slot = queue.Queue()
        with self._lock:
            if self._closed:
                raise AgentRpcError(-32000, "the %s rpc process exited" % self._label)
            self._pending[request_id] = slot
        record = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            record["params"] = params
        try:
            self._send(record)
            message = slot.get(timeout=timeout)
        except queue.Empty:
            with self._lock:
                self._pending.pop(request_id, None)
            raise AgentRpcError(-32001, "timed out waiting for %s" % method)
        except AgentRpcError:
            with self._lock:
                self._pending.pop(request_id, None)
            raise
        if "error" in message:
            error = message["error"] or {}
            raise AgentRpcError(error.get("code", -32000), error.get("message", ""))
        return message.get("result")

    def initialize(self):
        return self.request("initialize", {"capabilities": {"approvals": self._approvals}})

    def prompt(self, text, timeout=None):
        return self.request("prompt", {"text": text}, timeout=timeout)

    def abort(self):
        return self.request("abort")

    def ping(self):
        return self.request("ping")

    def shutdown(self):
        return self.request("shutdown")

    def close(self):
        if self._proc.poll() is None:
            try:
                self.shutdown()
            except AgentRpcError:
                pass
        try:
            self._proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self._proc.kill()
            self._proc.wait()
        self._reader.join(timeout=5)
        try:
            self._proc.stdin.close()
        except Exception:
            pass

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
        return False
