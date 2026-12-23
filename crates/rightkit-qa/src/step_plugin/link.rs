use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;

pub const FRAME_LIMIT: usize = 8 * 1024 * 1024;

pub struct Child {
    pub id: String,
    pub stderr_log: PathBuf,
}

pub struct Link {
    reader: Box<dyn BufRead>,
    writer: Box<dyn Write>,
    next: u64,
}

pub fn invalid(why: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, why.to_string())
}

impl Link {
    pub fn stdio() -> Self {
        Self {
            reader: Box::new(std::io::stdin().lock()),
            writer: Box::new(std::io::stdout().lock()),
            next: 0,
        }
    }

    pub fn read_frame(&mut self) -> std::io::Result<Option<Map<String, Value>>> {
        let mut line = String::new();
        loop {
            line.clear();
            if self.reader.read_line(&mut line)? == 0 {
                return Ok(None);
            }
            let text = line.trim();
            if text.is_empty() {
                continue;
            }
            if text.len() > FRAME_LIMIT {
                return Err(invalid("the runner sent a frame over the limit"));
            }
            return match serde_json::from_str::<Value>(text) {
                Ok(Value::Object(map)) => Ok(Some(map)),
                Ok(_) => Err(invalid("the runner sent a message that is not an object")),
                Err(e) => Err(invalid(&e.to_string())),
            };
        }
    }

    pub fn write_frame(&mut self, value: &Value) -> std::io::Result<()> {
        let mut text = serde_json::to_string(value).map_err(|e| invalid(&e.to_string()))?;
        if text.len() > FRAME_LIMIT {
            return Err(invalid("the message is over the frame limit"));
        }
        text.push('\n');
        self.writer.write_all(text.as_bytes())?;
        self.writer.flush()
    }

    pub fn spawn_op(&mut self, op: &str, fields: Value) -> Result<Value, String> {
        let mut message = match fields {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        self.next += 1;
        let id = self.next;
        message.insert("type".into(), json!("spawn"));
        message.insert("id".into(), json!(id));
        message.insert("op".into(), json!(op));
        self.write_frame(&Value::Object(message))
            .map_err(|e| format!("write the spawn request: {e}"))?;
        let answer = self
            .read_frame()
            .map_err(|e| format!("read the spawn result: {e}"))?
            .ok_or_else(|| "the runner closed the pipe before answering `spawn`".to_string())?;
        if answer.get("type").and_then(Value::as_str) != Some("spawn_result")
            || answer.get("id").and_then(Value::as_u64) != Some(id)
        {
            return Err(format!("expected the spawn_result for {id}"));
        }
        match answer.get("error").and_then(Value::as_str) {
            Some(error) => Err(error.to_string()),
            None => Ok(answer.get("value").cloned().unwrap_or(Value::Null)),
        }
    }

    pub fn start(
        &mut self,
        program: &str,
        args: &[String],
        stdin: bool,
        label: &str,
    ) -> Result<Child, String> {
        let started = self.spawn_op(
            "start",
            json!({"program": program, "args": args, "stdin": stdin, "label": label}),
        )?;
        let id = started
            .get("child")
            .and_then(Value::as_str)
            .ok_or_else(|| "the runner's start result has no `child`".to_string())?
            .to_string();
        let stderr_log = started
            .get("stderr_log")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_default();
        Ok(Child { id, stderr_log })
    }

    pub fn write(&mut self, child: &str, data: &str) -> Result<Value, String> {
        self.spawn_op("write", json!({"child": child, "data": data}))
    }

    pub fn close_stdin(&mut self, child: &str) -> Result<Value, String> {
        self.spawn_op("close_stdin", json!({"child": child}))
    }

    pub fn read(&mut self, child: &str, until: &str, timeout_ms: u64) -> Result<Value, String> {
        self.spawn_op(
            "read",
            json!({"child": child, "until": until, "timeout_ms": timeout_ms}),
        )
    }

    pub fn wait(&mut self, child: &str, timeout_ms: u64) -> Result<Value, String> {
        self.spawn_op("wait", json!({"child": child, "timeout_ms": timeout_ms}))
    }

    pub fn kill(&mut self, child: &str) -> Result<Value, String> {
        self.spawn_op("kill", json!({"child": child}))
    }
}
