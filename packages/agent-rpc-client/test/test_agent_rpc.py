import json
import os
import shutil
import sys
import tempfile
import threading
import time
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
from agent_rpc import AgentRpc, AgentRpcError

AGENT_SCRIPT = r"""
import json
import sys
import time

mode = sys.argv[1] if len(sys.argv) > 1 else "normal"


def send(record):
    sys.stdout.write(json.dumps(record) + "\n")
    sys.stdout.flush()


for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    req = json.loads(line)
    req_id = req.get("id")
    method = req.get("method")
    params = req.get("params") or {}
    if method == "initialize":
        if mode == "event-during-init":
            send({"jsonrpc": "2.0", "method": "event", "params": {"kind": "boot", "seq": 1}})
        send({"jsonrpc": "2.0", "id": req_id, "result": {"ok": True}})
    elif method == "ping":
        send({"jsonrpc": "2.0", "id": req_id, "result": "pong"})
    elif method == "prompt":
        text = params.get("text", "")
        if text == "hang":
            continue
        if text.startswith("burst:"):
            parts = text.split(":")
            prefix = parts[1]
            count = int(parts[2])
            for i in range(count):
                send({"jsonrpc": "2.0", "method": "event", "params": {"batch": prefix, "i": i}})
            send({"jsonrpc": "2.0", "id": req_id, "result": {"status": "completed", "text": prefix}})
        elif text == "expire":
            send({"jsonrpc": "2.0", "method": "approval/expired", "params": {"toolCallId": "t1", "reason": "timeout"}})
            send({"jsonrpc": "2.0", "id": req_id, "result": {"status": "completed", "text": "expired"}})
        else:
            send({"jsonrpc": "2.0", "id": req_id, "result": {"status": "completed", "text": text}})
    elif method == "shutdown":
        if mode == "hang-shutdown":
            continue
        if mode == "reply-then-hang":
            send({"jsonrpc": "2.0", "id": req_id, "result": {"exitCode": 0}})
            time.sleep(60)
            sys.exit(0)
        send({"jsonrpc": "2.0", "id": req_id, "result": {"exitCode": 0}})
        sys.exit(0)
"""


class AgentRpcTests(unittest.TestCase):
    def setUp(self):
        self.tmpdir = tempfile.mkdtemp(prefix="rk-agent-rpc-py-")
        with open(os.path.join(self.tmpdir, "rpc"), "w", encoding="utf-8") as fh:
            fh.write(AGENT_SCRIPT)

    def tearDown(self):
        shutil.rmtree(self.tmpdir, ignore_errors=True)

    def _open(self, mode="normal", **kwargs):
        return AgentRpc(sys.executable, args=[mode], cwd=self.tmpdir, **kwargs)

    def test_shutdown_watchdog_kills_unresponsive_child_and_settles_pending(self):
        rpc = self._open(mode="hang-shutdown", name="stuck")
        self.assertEqual(rpc.ping(), "pong")

        errors = []
        started = threading.Event()

        def hang_prompt():
            started.set()
            try:
                rpc.prompt("hang")
            except AgentRpcError as err:
                errors.append(err)

        worker = threading.Thread(target=hang_prompt)
        worker.start()
        started.wait(timeout=2)
        time.sleep(0.05)

        t0 = time.monotonic()
        rpc.close(timeout=0.3)
        elapsed = time.monotonic() - t0

        worker.join(timeout=2)
        self.assertFalse(worker.is_alive())
        self.assertLess(elapsed, 3.0)
        self.assertIsNotNone(rpc._proc.poll())
        self.assertEqual(len(errors), 1)
        self.assertIn(errors[0].code, (-32001, -32000))

    def test_shutdown_watchdog_kills_child_that_replies_then_hangs(self):
        rpc = self._open(mode="reply-then-hang")
        self.assertEqual(rpc.ping(), "pong")
        t0 = time.monotonic()
        rpc.close(timeout=0.3)
        elapsed = time.monotonic() - t0
        self.assertLess(elapsed, 3.0)
        self.assertIsNotNone(rpc._proc.poll())

    def test_on_event_callback_can_call_ping_while_outer_request_in_flight(self):
        rpc = self._open(mode="event-during-init")
        ping_results = []
        expired_results = []
        done = threading.Event()

        def handle_event(params):
            ping_results.append((params, rpc.ping()))
            done.set()

        def handle_expired(params):
            expired_results.append((params, rpc.ping()))

        rpc.on_event(handle_event)
        rpc.on_expired(handle_expired)

        init_result = rpc.request("initialize", {"capabilities": {"approvals": True}}, timeout=2.0)
        self.assertEqual(init_result, {"ok": True})
        self.assertTrue(done.wait(timeout=2.0), "on_event callback did not finish")
        self.assertEqual(ping_results, [({"kind": "boot", "seq": 1}, "pong")])

        prompt_result = rpc.prompt("expire", timeout=2.0)
        self.assertEqual(prompt_result["text"], "expired")
        rc = rpc.close(timeout=2.0)
        self.assertEqual(rc, 0)
        self.assertEqual(expired_results, [({"toolCallId": "t1", "reason": "timeout"}, "pong")])

    def test_bounded_and_callback_only_event_retention(self):
        # Bounded events, raw_lines disabled by default
        rpc = self._open(max_events=5)
        seen = []
        rpc.on_event(seen.append)
        for batch in ("a", "b", "c"):
            res = rpc.prompt("burst:%s:10" % batch, timeout=3.0)
            self.assertEqual(res["text"], batch)
        self.assertEqual(rpc.close(timeout=2.0), 0)

        self.assertEqual(len(seen), 30)
        self.assertEqual(seen[0], {"batch": "a", "i": 0})
        self.assertEqual(seen[-1], {"batch": "c", "i": 9})
        self.assertEqual(len(rpc.events), 5)
        self.assertEqual(list(rpc.events), [{"batch": "c", "i": i} for i in range(5, 10)])
        self.assertEqual(len(rpc.raw_lines), 0)

        # Callback-only mode (max_events=0, max_raw_lines=0)
        rpc_cb = self._open(max_events=0, max_raw_lines=0)
        seen_cb = []
        rpc_cb.on_event(seen_cb.append)
        rpc_cb.prompt("burst:only:12", timeout=3.0)
        self.assertEqual(rpc_cb.close(timeout=2.0), 0)
        self.assertEqual(len(seen_cb), 12)
        self.assertEqual(len(rpc_cb.events), 0)
        self.assertEqual(len(rpc_cb.raw_lines), 0)

        # Opt-in unbounded diagnostic capture
        rpc_full = self._open(max_events=None, max_raw_lines=None)
        rpc_full.prompt("burst:full:8", timeout=3.0)
        self.assertEqual(rpc_full.close(timeout=2.0), 0)
        self.assertEqual(len(rpc_full.events), 8)
        self.assertGreaterEqual(len(rpc_full.raw_lines), 9)


if __name__ == "__main__":
    unittest.main()
