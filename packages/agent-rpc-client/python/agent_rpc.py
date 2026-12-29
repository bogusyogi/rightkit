import collections
import itertools
import json
import queue
import subprocess
import threading
import time

__all__ = ["AgentRpc", "AgentRpcError"]


class AgentRpcError(Exception):

    def __init__(self, code, message):
        super().__init__("%s: %s" % (code, message))
        self.code = code
        self.message = message


class AgentRpc:
    def __init__(self, binary, args=(), cwd=None, env=None,
                 approvals=True, approval_timeout_secs=None, name="agent",
                 max_events=1000, max_raw_lines=0, notification_queue_size=1024):
        if max_events is not None and max_events < 0:
            raise ValueError("max_events must be >= 0 or None")
        if max_raw_lines is not None and max_raw_lines < 0:
            raise ValueError("max_raw_lines must be >= 0 or None")
        if notification_queue_size <= 0:
            raise ValueError("notification_queue_size must be > 0")
        self._label = name
        self._approvals = bool(approvals)
        self._max_events = max_events
        self._max_raw_lines = max_raw_lines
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
        self._notify_stopped = False
        self._on_event = None
        self._on_approval = None
        self._on_expired = None
        self.events = collections.deque(maxlen=max_events)
        self.raw_lines = collections.deque(maxlen=max_raw_lines)
        self.dropped_notifications = 0
        self._notify_queue = queue.Queue(maxsize=notification_queue_size)
        self._notify_stop = object()
        self._notify_worker = threading.Thread(target=self._notify_loop, daemon=True)
        self._notify_worker.start()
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

    def _fail_all(self, code, message, mark_closed=False):
        with self._lock:
            if mark_closed:
                self._closed = True
            waiting = list(self._pending.values())
            self._pending.clear()
        error = {"error": {"code": code, "message": message}}
        for slot in waiting:
            slot.put(error)

    def _enqueue_notification(self, kind, params):
        item = (kind, params)
        while True:
            try:
                self._notify_queue.put_nowait(item)
                return
            except queue.Full:
                try:
                    dropped = self._notify_queue.get_nowait()
                    if dropped is self._notify_stop:
                        self._notify_queue.put_nowait(self._notify_stop)
                        return
                    self.dropped_notifications += 1
                except queue.Empty:
                    pass

    def _notify_loop(self):
        while True:
            item = self._notify_queue.get()
            if item is self._notify_stop:
                return
            kind, params = item
            if kind == "event":
                cb = self._on_event
                if cb:
                    self._safe(cb, params)
            elif kind == "approval/expired":
                cb = self._on_expired
                if cb:
                    self._safe(cb, params)

    def _stop_notify_worker(self):
        with self._lock:
            if self._notify_stopped:
                return
            self._notify_stopped = True
        while True:
            try:
                self._notify_queue.put_nowait(self._notify_stop)
                return
            except queue.Full:
                try:
                    dropped = self._notify_queue.get_nowait()
                    if dropped is self._notify_stop:
                        self._notify_queue.put_nowait(self._notify_stop)
                        return
                    self.dropped_notifications += 1
                except queue.Empty:
                    pass

    def _read_loop(self):
        try:
            for line in self._proc.stdout:
                line = line.strip()
                if not line:
                    continue
                if self._max_raw_lines != 0:
                    self.raw_lines.append(line)
                try:
                    message = json.loads(line)
                except ValueError:
                    continue
                self._route(message)
        except (OSError, ValueError):
            pass
        finally:
            self._fail_all(-32000, "the %s rpc process exited" % self._label, mark_closed=True)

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
            if self._max_events != 0:
                self.events.append(params)
            if self._on_event is not None:
                self._enqueue_notification("event", params)
        elif method == "approval/request":
            threading.Thread(target=self._answer_approval, args=(params,), daemon=True).start()
        elif method == "approval/expired":
            if self._on_expired is not None:
                self._enqueue_notification("approval/expired", params)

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

    def shutdown(self, timeout=None):
        return self.request("shutdown", timeout=timeout)

    def _force_kill(self):
        try:
            self._proc.kill()
        except OSError:
            pass
        try:
            if self._proc.stdin is not None:
                self._proc.stdin.close()
        except Exception:
            pass
        self._fail_all(-32001, "timed out shutting down %s rpc process" % self._label, mark_closed=True)

    def close(self, timeout=10):
        budget = max(0.0, float(timeout))
        deadline = time.monotonic() + budget
        watchdog = None
        if self._proc.poll() is None:
            watchdog = threading.Timer(budget, self._force_kill)
            watchdog.daemon = True
            watchdog.start()
        try:
            if self._proc.poll() is None:
                remaining = max(0.0, deadline - time.monotonic())
                try:
                    self.shutdown(timeout=remaining)
                except AgentRpcError:
                    pass
            remaining = max(0.0, deadline - time.monotonic())
            try:
                self._proc.wait(timeout=remaining)
            except subprocess.TimeoutExpired:
                self._force_kill()
                self._proc.wait()
        finally:
            if watchdog is not None:
                watchdog.cancel()
        try:
            if self._proc.stdin is not None:
                self._proc.stdin.close()
        except Exception:
            pass
        if threading.current_thread() is not self._reader:
            self._reader.join(timeout=5)
        try:
            if self._proc.stdout is not None:
                self._proc.stdout.close()
        except Exception:
            pass
        self._stop_notify_worker()
        if threading.current_thread() is not self._notify_worker:
            self._notify_worker.join(timeout=5)
        return self._proc.returncode

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
        return False
