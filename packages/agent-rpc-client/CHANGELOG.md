# Changelog

## 0.1.1

- Fix: `close()` in both the Node and Python clients now arms one shared shutdown watchdog before sending `shutdown`, bounding the write, reply and process wait under a single deadline, terminating and reaping unresponsive children and settling pending requests on expiry.
- Fix: Python `on_event` and `on_expired` callbacks now run on a dedicated ordered worker thread backed by a bounded queue instead of the stdout reader thread, so callbacks may issue client requests such as `ping()` without deadlocking response routing.
- Fix: Python event and raw-line retention is now bounded/opt-in via `max_events` (default `1000`, `0` for callback-only, `None` for unbounded) and `max_raw_lines` (default `0`, `None` for unbounded) using `collections.deque`.

## 0.1.0

- First version: the Node client with its types and the Python client. `binary` is required and `name` sets the wording of error messages.
