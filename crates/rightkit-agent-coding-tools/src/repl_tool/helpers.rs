use std::pin::Pin;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

/// Read one newline-terminated line of the REPL pipe with a hard byte bound: an
/// unbounded read would let a runaway helper grow session memory without limit.
async fn read_frame_bounded(
    reader: &mut BufReader<Pin<Box<dyn AsyncRead + Send>>>,
    limit: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut frame = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            // EOF: a partial frame still counts if bytes were read.
            return Ok(if frame.is_empty() { None } else { Some(frame) });
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            frame.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            return Ok(Some(frame));
        }
        let remaining = limit.saturating_sub(frame.len());
        if remaining == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("REPL frame exceeds {limit} byte limit"),
            ));
        }
        let take = available.len().min(remaining);
        frame.extend_from_slice(&available[..take]);
        reader.consume(take);
    }
}

/// What a helper puts before its reply, so the reply is told apart from other writes to the pipe.
const FRAME_MARKER: &[u8] = b"\x1erk-repl-frame\x1e";

/// The helper's reply, and what the evaluation wrote to the same pipe before it (a child process,
/// a raw descriptor write), cut at `limit` bytes. `None` when the pipe closes without a reply.
pub(super) async fn read_reply_bounded(
    reader: &mut BufReader<Pin<Box<dyn AsyncRead + Send>>>,
    limit: usize,
) -> std::io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    let mut other = Vec::new();
    while let Some(mut line) = read_frame_bounded(reader, limit).await? {
        if line.starts_with(FRAME_MARKER) {
            line.drain(..FRAME_MARKER.len());
            // The helper's reply begins with a newline of its own (`\r\n` from Python on
            // Windows), which is not output.
            if other.ends_with(b"\n") {
                other.pop();
                if other.ends_with(b"\r") {
                    other.pop();
                }
            }
            return Ok(Some((line, other)));
        }
        line.push(b'\n');
        let room = limit.saturating_sub(other.len());
        other.extend_from_slice(&line[..line.len().min(room)]);
    }
    Ok(None)
}

/// The Python arguments before the helper. `-X utf8`: requests are UTF-8, and without it Windows
/// Python reads a pipe with the ANSI code page.
pub(super) const PYTHON_ARGS: &[&str] = &["-X", "utf8", "-u", "-c"];

pub(super) fn node_command() -> String {
    if !crate::tool_options::node_env_disabled() {
        if let Ok(path) = std::env::var(rightkit_agent_config::env_name("NODE")) {
            if !path.trim().is_empty() {
                return path;
            }
        }
    }

    #[cfg(windows)]
    {
        if let Ok(user_profile) = std::env::var("USERPROFILE") {
            let bundled = std::path::PathBuf::from(user_profile)
                .join(".cache")
                .join("codex-runtimes")
                .join("codex-primary-runtime")
                .join("dependencies")
                .join("node")
                .join("bin")
                .join("node.exe");
            if bundled.exists() {
                return bundled.to_string_lossy().into_owned();
            }
        }
    }

    "node".to_string()
}

/// CQ-16: the `language` enum may only advertise runtimes whose backing
/// executable actually resolves on this host — an advertised-but-absent
/// runtime is a guaranteed `start` failure. Probed once per process; PATH
/// is stable for a session's lifetime.
pub(crate) fn available_languages() -> &'static [&'static str] {
    static LANGS: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    LANGS
        .get_or_init(|| {
            let mut langs = Vec::new();
            // Mirror the spawn targets in `spawn_session` exactly.
            let python_exe = if cfg!(windows) { "python" } else { "python3" };
            if executable_on_path(python_exe) {
                langs.push("python");
            }
            if node_runtime_available() {
                langs.push("node");
            }
            langs
        })
        .as_slice()
}

pub(crate) fn node_runtime_available() -> bool {
    // `node_command` resolves the host's `NODE` override variable (unless the host option
    // `node_env_disabled` is on), then the bundled runtime, then the bare PATH fallback — a
    // non-"node" result means a concrete path won.
    node_command() != "node" || executable_on_path("node")
}

pub(crate) fn executable_on_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        if std::fs::metadata(dir.join(name)).is_ok_and(|m| m.is_file()) {
            return true;
        }
        #[cfg(windows)]
        {
            // Executables carry an extension; check each PATHEXT suffix.
            std::env::var_os("PATHEXT").is_some_and(|exts| {
                exts.to_string_lossy().split(';').any(|ext| {
                    !ext.is_empty()
                        && std::fs::metadata(dir.join(format!("{name}{}", ext.to_lowercase())))
                            .is_ok_and(|m| m.is_file())
                })
            })
        }
        #[cfg(not(windows))]
        {
            false
        }
    })
}

/// The file name the Python helper gives the code it compiles, which a traceback shows, as the
/// default host spells it.
const REPL_TRACEBACK_NAME: &str = "<rightkit-agent-repl>";

/// `source` with the traceback file name of the default host replaced by the running host's
/// (`<coderight-repl>` for a host named `CodeRight`); the default host's bytes are unchanged. Applied
/// each time a session starts, so it follows the host's naming at that time.
pub(super) fn host_named_helper(source: &str) -> String {
    source.replace(
        REPL_TRACEBACK_NAME,
        &format!("<{}-repl>", crate::host_names::agent_slug()),
    )
}

pub(super) const PYTHON_HELPER: &str = r#"
import ast
import contextlib
import io
import json
import signal
import sys
import threading
import traceback

ns = {}

# A BaseException, so a snippet's own `except Exception` cannot swallow the interrupt.
class EvalTimeout(BaseException):
    pass

def on_alarm(signum, frame):
    raise EvalTimeout()

def start_timer(ms):
    """Stop the evaluation after `ms` milliseconds. An interval timer when the confinement allows it; otherwise a watcher
    thread that raises the same exception in this thread (it cannot cut a blocking call short, the caller's own deadline
    still covers that). Returns a stop function, or None when neither is available."""
    if hasattr(signal, "setitimer"):
        try:
            signal.signal(signal.SIGALRM, on_alarm)
            signal.setitimer(signal.ITIMER_REAL, ms / 1000.0)
            return lambda: signal.setitimer(signal.ITIMER_REAL, 0)
        except (OSError, ValueError):
            pass
    try:
        import ctypes
        target = threading.get_ident()
        state = {"done": False}

        def fire():
            if not state["done"]:
                ctypes.pythonapi.PyThreadState_SetAsyncExc(ctypes.c_ulong(target), ctypes.py_object(EvalTimeout))

        watcher = threading.Timer(ms / 1000.0, fire)
        watcher.daemon = True
        watcher.start()

        def stop():
            state["done"] = True
            watcher.cancel()

        return stop
    except Exception:
        return None

def reply(frame):
    # The leading newline ends whatever a child process left on the line.
    print("\n\x1erk-repl-frame\x1e" + json.dumps(frame), flush=True)

def split_expr(src):
    tree = ast.parse(src, mode="exec")
    if tree.body and isinstance(tree.body[-1], ast.Expr):
        body = tree.body[:-1]
        expr = ast.Expression(tree.body[-1].value)
        ast.fix_missing_locations(expr)
        mod = ast.Module(body=body, type_ignores=[])
        ast.fix_missing_locations(mod)
        return mod, expr
    return tree, None

for line in sys.stdin:
    req = {}
    try:
        req = json.loads(line)
        code = req.get("code", "")
        out = io.StringIO()
        err = io.StringIO()
        result = None
        timeout_ms = req.get("timeout_ms")
        stop_timer = start_timer(timeout_ms) if timeout_ms else None
        try:
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                mod, expr = split_expr(code)
                exec(compile(mod, "<rightkit-agent-repl>", "exec"), ns, ns)
                if expr is not None:
                    result = eval(compile(expr, "<rightkit-agent-repl>", "eval"), ns, ns)
        finally:
            if stop_timer is not None:
                stop_timer()
        reply({
            "ok": True,
            "id": req.get("id"),
            "stdout": out.getvalue(),
            "stderr": err.getvalue(),
            "result": "" if result is None else repr(result),
        })
    except EvalTimeout:
        # The evaluation stopped; the namespace and the process are intact.
        reply({
            "ok": False,
            "id": req.get("id"),
            "stdout": locals().get("out", io.StringIO()).getvalue(),
            "stderr": locals().get("err", io.StringIO()).getvalue(),
            "error": "Evaluation interrupted after %s ms; the session and its variables are kept." % req.get("timeout_ms"),
        })
    except Exception:
        reply({
            "ok": False,
            "id": req.get("id"),
            "stdout": locals().get("out", io.StringIO()).getvalue(),
            "stderr": locals().get("err", io.StringIO()).getvalue(),
            "error": traceback.format_exc(),
        })
"#;

pub(super) const NODE_HELPER: &str = r#"
const readline = require('readline');
const vm = require('vm');
const { Console } = require('console');
const { Writable } = require('stream');
let stdout = '';
let stderr = '';
const capture = (append) => new Writable({ decodeStrings: false, write(chunk, encoding, done) { append(String(chunk)); done(); } });
// A whole console of its own: any method the helper's console lacks would write to the reply pipe.
const context = vm.createContext({ console: new Console(capture((text) => { stdout += text; }), capture((text) => { stderr += text; })) });
const reply = (frame) => process.stdout.write('\n\x1erk-repl-frame\x1e' + JSON.stringify(frame) + '\n');
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });

rl.on('line', (line) => {
  stdout = '';
  stderr = '';
  let req = null;
  try {
    req = JSON.parse(line);
    // `timeout` stops a runaway synchronous snippet without ending the process or its variables.
    const result = vm.runInContext(req.code || '', context, req.timeout_ms ? { timeout: req.timeout_ms } : {});
    reply({
      ok: true,
      id: req.id === undefined ? null : req.id,
      stdout,
      stderr,
      result: result === undefined ? '' : String(result),
    });
  } catch (error) {
    reply({
      ok: false,
      id: req === null || req.id === undefined ? null : req.id,
      stdout,
      stderr,
      error: error && error.stack ? error.stack : String(error),
    });
  }
});
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Runs one evaluation in the real helper and returns its reply and the other pipe bytes.
    async fn evaluate(program: &str, args: &[&str], code: &str) -> (serde_json::Value, String) {
        let mut child = rightkit_child_process::command_std(program)
            .args(args)
            .env_remove("PYTHONUTF8")
            .env_remove("PYTHONIOENCODING")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let request = serde_json::json!({"id": 0, "code": code}).to_string();
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        let output = child.wait_with_output().unwrap().stdout;
        let mut reader = BufReader::new(
            Box::pin(std::io::Cursor::new(output)) as Pin<Box<dyn AsyncRead + Send>>
        );
        let (frame, other) = read_reply_bounded(&mut reader, 65_536)
            .await
            .unwrap()
            .expect("a reply");
        (
            serde_json::from_slice(&frame).unwrap(),
            String::from_utf8_lossy(&other).into_owned(),
        )
    }

    #[tokio::test]
    async fn raw_writes_to_the_pipe_are_kept_apart_from_the_reply() {
        let python = if cfg!(windows) { "python" } else { "python3" };
        if !executable_on_path(python) {
            return;
        }
        let mut args = PYTHON_ARGS.to_vec();
        args.push(PYTHON_HELPER);
        let code = "import os\nos.write(1, b'raw')\nlen('\u{e9}')";
        let (reply, other) = evaluate(python, &args, code).await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["result"], "1", "non-ASCII code is read as UTF-8");
        assert_eq!(other, "raw");
    }

    #[tokio::test]
    async fn the_newline_before_a_reply_is_not_output() {
        for (before, expected) in [("\n", ""), ("\r\n", ""), ("a\r\n\r\n", "a\r\n")] {
            let mut pipe = before.as_bytes().to_vec();
            pipe.extend_from_slice(FRAME_MARKER);
            pipe.extend_from_slice(b"{}\n");
            let mut reader = BufReader::new(
                Box::pin(std::io::Cursor::new(pipe)) as Pin<Box<dyn AsyncRead + Send>>
            );
            let (_, other) = read_reply_bounded(&mut reader, 65_536)
                .await
                .unwrap()
                .expect("a reply");
            assert_eq!(other, expected.as_bytes(), "{before:?}");
        }
    }

    #[tokio::test]
    async fn every_console_method_is_captured() {
        if !node_runtime_available() {
            return;
        }
        let code = "console.info('info'); console.debug('debug'); console.table([7])";
        let (reply, other) = evaluate(&node_command(), &["-e", NODE_HELPER], code).await;
        let stdout = reply["stdout"].as_str().unwrap();
        for part in ["info", "debug", "7"] {
            assert!(stdout.contains(part), "{stdout}");
        }
        assert_eq!(other.trim(), "");
    }
}
