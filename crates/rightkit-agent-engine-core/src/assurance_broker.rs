//! Host-owned H2 assurance broker.
//!
//! This module owns task/turn identity and trusted tool receipts.  It does
//! not evaluate proof itself: the Sentinel/Beacon adapter consumes the
//! projection through `AssurancePlane`.  Keeping receipt issuance here makes
//! it impossible for model-authored tool output to become trusted evidence.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA: &str = "orthic.tool-receipt.v1";
/// The receipt issuer of a host that has not named itself ([`host_issuer`] follows the host).
pub const HOST_ISSUER: &str = "rightkit-agent-host";

/// The short name this host calls its agent in persisted and wire strings: `rightkit-agent` until
/// the host names itself with `rightkit_agent_config::set_env_prefix`, then the host's own
/// lower-case name (`myapp`).
pub(crate) fn host_agent_name() -> String {
    let slug = rightkit_agent_config::host_slug();
    if slug == "rightkit" {
        "rightkit-agent".to_string()
    } else {
        slug
    }
}

/// The issuer id this host stamps on its tool receipts and checks on read: [`HOST_ISSUER`] by
/// default, `<host>-host` for a host that named itself (`myapp-host`).
pub fn host_issuer() -> String {
    format!("{}-host", host_agent_name())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckSpec {
    pub criterion_id: String,
    pub critical: bool,
    pub evidence_class: String,
    pub operation: String,
    pub source_generation_required: bool,
    pub command_pattern_or_test_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskContract {
    pub schema: String,
    pub task_id: String,
    pub trace_id: String,
    pub session_id: String,
    pub user_request_digest: String,
    pub repository_scope: Vec<String>,
    pub criteria: Vec<CheckSpec>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolReceipt {
    pub schema: String,
    pub task_id: String,
    pub turn_id: String,
    pub tool_call_id: String,
    pub issuer_id: String,
    pub issuer_capability_digest: String,
    pub tool_class: String,
    pub operation: String,
    pub scope: Vec<String>,
    pub input_digest: String,
    pub output_digest: String,
    pub exit_status: i32,
    pub started_at: String,
    pub completed_at: String,
    pub source_generation_id: Option<String>,
    pub signature_or_mac: String,
    pub criterion_ids: Vec<String>,
    pub invalidated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GateDecision {
    pub allowed: bool,
    pub reason: String,
    pub repair_packet: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceLocator {
    pub path: String,
    pub start_line: Option<u32>,
    pub start_column: Option<u32>,
    pub end_line: Option<u32>,
    pub end_column: Option<u32>,
    pub symbol: Option<String>,
    pub source_digest: String,
}

/// Parse `path:line:column[-line:column]` without treating `C:` as a range
/// separator.  A `#` separator is also accepted for paths containing colons.
pub fn source_locator(raw: &str, source: &[u8]) -> SourceLocator {
    let raw = raw.trim();
    let (path, range): (String, Option<String>) = raw
        .rsplit_once('#')
        .map(|(path, range)| (path.to_string(), Some(range.to_string())))
        .or_else(|| split_line_suffix(raw))
        .unwrap_or((raw.to_string(), None));
    let (start_line, start_column, end_line, end_column) = range
        .as_deref()
        .and_then(parse_range)
        .unwrap_or((None, None, None, None));
    SourceLocator {
        path: normalize_path(&path),
        start_line,
        start_column,
        end_line,
        end_column,
        symbol: None,
        source_digest: digest(source),
    }
}

fn split_line_suffix(raw: &str) -> Option<(String, Option<String>)> {
    if let Some(dash) = raw.rfind('-') {
        let (left, right) = raw.split_at(dash);
        let right = right.strip_prefix('-')?;
        let (end_line, end_column) = right.split_once(':')?;
        if end_line.parse::<u32>().is_ok() && end_column.parse::<u32>().is_ok() {
            let (prefix, start_column) = left.rsplit_once(':')?;
            let (path, start_line) = prefix.rsplit_once(':')?;
            if start_line.parse::<u32>().is_ok() && start_column.parse::<u32>().is_ok() {
                return Some((
                    path.to_string(),
                    Some(format!(
                        "{start_line}:{start_column}-{end_line}:{end_column}"
                    )),
                ));
            }
        }
    }
    let mut pieces = raw.rsplitn(3, ':');
    let last = pieces.next()?;
    let middle = pieces.next()?;
    let path = pieces.next()?;
    if last.parse::<u32>().is_err() || middle.parse::<u32>().is_err() {
        return None;
    }
    // A Windows drive prefix has no bearing on this suffix split: rsplitn
    // finds the final two numeric fields rather than the first colon.
    Some((path.to_string(), Some(format!("{middle}:{last}"))))
}

/// Start line/column and end line/column, each absent when the range omits it.
type ParsedRange = (Option<u32>, Option<u32>, Option<u32>, Option<u32>);

/// Everything one tool receipt records. Grouped rather than passed positionally
/// because eleven same-typed `impl Into<String>` parameters in a row are
/// trivially transposable at a call site and the compiler cannot catch it.
pub struct ReceiptRequest<'a> {
    pub turn_id: String,
    pub tool_call_id: String,
    pub tool_class: String,
    pub operation: String,
    pub scope: Vec<String>,
    pub input: &'a [u8],
    pub output: &'a [u8],
    pub exit_status: i32,
    pub source_generation_id: Option<String>,
    pub criterion_ids: Vec<String>,
}

fn parse_range(range: &str) -> Option<ParsedRange> {
    let (start, end) = range
        .split_once('-')
        .map_or((range, None), |(a, b)| (a, Some(b)));
    let (start_line, start_column) = start.split_once(':')?;
    let (end_line, end_column) = match end {
        Some(value) => value
            .split_once(':')
            .map_or((None, None), |(line, column)| (Some(line), Some(column))),
        None => (None, None),
    };
    Some((
        start_line.parse().ok(),
        start_column.parse().ok(),
        end_line.and_then(|value| value.parse().ok()),
        end_column.and_then(|value| value.parse().ok()),
    ))
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ProjectionRecord {
    Task {
        contract: TaskContract,
    },
    Receipt {
        receipt: ToolReceipt,
    },
    Close {
        task_id: String,
        ledger_digest: String,
    },
}

/// Persistent, incremental host projection.  The append-only ledger is a
/// local transport for the Beacon adapter; it is not a second proof store.
pub struct AssuranceBroker {
    path: PathBuf,
    /// The host's secret every ledger line is signed with; never in a workspace.
    key: [u8; 32],
    contract: Option<TaskContract>,
    receipts: HashMap<String, ToolReceipt>,
}

impl AssuranceBroker {
    pub fn open(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        let path = path.into();
        let mut broker = Self {
            path,
            key: host_key()?,
            contract: None,
            receipts: HashMap::new(),
        };
        broker.replay()?;
        Ok(broker)
    }

    pub fn contract(&self) -> Option<&TaskContract> {
        self.contract.as_ref()
    }

    pub fn receipts(&self) -> impl Iterator<Item = &ToolReceipt> {
        self.receipts.values()
    }

    pub fn receipt(&self, tool_call_id: &str) -> Option<&ToolReceipt> {
        self.receipts.get(tool_call_id)
    }

    pub fn begin_task(
        &mut self,
        session_id: impl Into<String>,
        task_id: impl Into<String>,
        trace_id: impl Into<String>,
        user_request: &str,
        repository_scope: Vec<String>,
        criteria: Vec<CheckSpec>,
    ) -> std::io::Result<TaskContract> {
        let contract = TaskContract {
            schema: "orthic.task-envelope.v1".into(),
            task_id: task_id.into(),
            trace_id: trace_id.into(),
            session_id: session_id.into(),
            user_request_digest: digest(user_request.as_bytes()),
            repository_scope,
            criteria,
            created_at: now(),
        };
        self.append(&ProjectionRecord::Task {
            contract: contract.clone(),
        })?;
        self.contract = Some(contract.clone());
        self.receipts.clear();
        Ok(contract)
    }

    /// Safety gate owned by the host.  Beacon may strengthen this decision;
    /// this method only rejects calls that are outside the declared scope.
    pub fn safety_gate(&self, scope: &[String]) -> GateDecision {
        let Some(contract) = &self.contract else {
            return GateDecision::blocked("task contract has not been created");
        };
        let allowed = scope.iter().all(|item| {
            contract.repository_scope.iter().any(|root| {
                rightkit_agent_coding_tools::read_file::path_is_within(
                    std::path::Path::new(item),
                    std::path::Path::new(root),
                )
            })
        });
        if allowed {
            GateDecision::allow()
        } else {
            GateDecision::blocked("tool scope exceeds task repository grant")
        }
    }

    pub fn issue_receipt(&mut self, request: ReceiptRequest<'_>) -> std::io::Result<ToolReceipt> {
        let ReceiptRequest {
            turn_id,
            tool_call_id,
            tool_class,
            operation,
            scope,
            input,
            output,
            exit_status,
            source_generation_id,
            criterion_ids,
        } = request;
        let Some(contract) = &self.contract else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "task contract has not been created",
            ));
        };
        let safety = self.safety_gate(&scope);
        if !safety.allowed {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                safety.reason,
            ));
        }
        let started_at = now();
        let completed_at = now();
        let input_digest = digest(input);
        let output_digest = digest(output);
        let issuer = host_issuer();
        let issuer_capability_digest = digest(format!("{issuer}:tool-broker:v1").as_bytes());
        let signature_or_mac = digest(
            format!(
                "{}/{}/{}/{}/{}/{}/{}",
                contract.task_id,
                turn_id,
                tool_call_id,
                input_digest,
                output_digest,
                exit_status,
                issuer_capability_digest
            )
            .as_bytes(),
        );
        let criterion_ids = if criterion_ids.is_empty() {
            contract
                .criteria
                .iter()
                .filter(|criterion| criterion.operation == operation.as_str())
                .map(|criterion| criterion.criterion_id.clone())
                .collect()
        } else {
            criterion_ids
        };
        let receipt = ToolReceipt {
            schema: SCHEMA.into(),
            task_id: contract.task_id.clone(),
            turn_id,
            tool_call_id,
            issuer_id: issuer,
            issuer_capability_digest,
            tool_class,
            operation,
            scope,
            input_digest,
            output_digest,
            exit_status,
            started_at,
            completed_at,
            source_generation_id,
            signature_or_mac,
            criterion_ids,
            invalidated: false,
        };
        self.append(&ProjectionRecord::Receipt {
            receipt: receipt.clone(),
        })?;
        self.receipts
            .insert(receipt.tool_call_id.clone(), receipt.clone());
        Ok(receipt)
    }

    pub fn completion_gate(&self) -> GateDecision {
        let Some(contract) = &self.contract else {
            return GateDecision::blocked("task contract has not been created");
        };
        let mut missing = Vec::new();
        for spec in contract.criteria.iter().filter(|spec| spec.critical) {
            let found = self.receipts.values().any(|receipt| {
                !receipt.invalidated
                    && receipt.exit_status == 0
                    && receipt.operation == spec.operation
                    && receipt
                        .criterion_ids
                        .iter()
                        .any(|id| id == &spec.criterion_id)
                    && (!spec.source_generation_required || receipt.source_generation_id.is_some())
            });
            if !found {
                missing.push(format!("missing valid evidence for {}", spec.criterion_id));
            }
        }
        if missing.is_empty() {
            GateDecision::allow()
        } else {
            GateDecision {
                allowed: false,
                reason: "critical criteria are not proven".into(),
                repair_packet: missing,
            }
        }
    }

    /// Response gate: an outgoing completion claim cannot exceed the host's
    /// current criterion proof. The response text is intentionally not trusted
    /// as evidence; only the already-issued receipts can authorize completion.
    pub fn response_gate(&self) -> GateDecision {
        self.completion_gate()
    }

    pub fn close_transactionally(&mut self) -> std::io::Result<GateDecision> {
        let gate = self.completion_gate();
        if !gate.allowed {
            return Ok(gate);
        }
        let ledger_digest = self.ledger_digest();
        self.append(&ProjectionRecord::Close {
            task_id: self
                .contract
                .as_ref()
                .map(|c| c.task_id.clone())
                .unwrap_or_default(),
            ledger_digest,
        })?;
        Ok(gate)
    }

    fn ledger_digest(&self) -> String {
        let mut ids: Vec<_> = self
            .receipts
            .values()
            .map(|r| r.tool_call_id.as_str())
            .collect();
        ids.sort_unstable();
        digest(ids.join("\n").as_bytes())
    }

    fn append(&self, record: &ProjectionRecord) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
            // #440: the broker log is local runtime state inside the user's
            // workspace. A self-ignoring `.gitignore` keeps it out of
            // `git status` and out of `/commit`'s `git add -A`.
            // Only in the broker's own `sentinel` directory: never write a
            // match-everything ignore file into a workspace root.
            let ignore = parent.join(".gitignore");
            let own_dir = parent.file_name().and_then(|name| name.to_str()) == Some("sentinel");
            if own_dir && !ignore.exists() {
                if let Err(error) = fs::write(&ignore, "*\n") {
                    tracing::warn!(
                        path = %ignore.display(),
                        %error,
                        "could not write the broker log's self-ignoring .gitignore"
                    );
                }
            }
        }
        let mut value = serde_json::to_value(record).map_err(std::io::Error::other)?;
        let mac = line_mac(&self.key, &value)?;
        value["mac"] = mac.into();
        let mut line = serde_json::to_vec(&value).map_err(std::io::Error::other)?;
        line.push(b'\n');
        rightkit_fs::append_record(&self.path, &line, rightkit_fs::AppendOptions::default())
            .map(|_| ())
            .map_err(std::io::Error::other)
    }

    fn replay(&mut self) -> std::io::Result<()> {
        // A ledger that is not there is empty; one that cannot be read is an error, never empty.
        let body = match fs::read_to_string(&self.path) {
            Ok(body) => body,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        // Close off a torn last line, or the next record would be written onto its end.
        if !body.is_empty() && !body.ends_with('\n') {
            rightkit_fs::append_record(&self.path, b"\n", rightkit_fs::AppendOptions::default())
                .map_err(std::io::Error::other)?;
        }
        for line in body.lines().filter(|line| !line.trim().is_empty()) {
            // Whoever can write the workspace can write this file: a line counts only with the
            // host's signature, and one without it is passed over.
            let Some(record) = signed_record(&self.key, line) else {
                tracing::warn!(path = %self.path.display(), "a ledger line without the host's signature is ignored");
                continue;
            };
            match record {
                ProjectionRecord::Task { contract } => {
                    self.contract = Some(contract);
                    self.receipts.clear();
                }
                ProjectionRecord::Receipt { receipt } => {
                    if self
                        .contract
                        .as_ref()
                        .is_some_and(|c| c.task_id == receipt.task_id)
                    {
                        self.receipts.insert(receipt.tool_call_id.clone(), receipt);
                    }
                }
                ProjectionRecord::Close { .. } => {}
            }
        }
        Ok(())
    }
}

impl GateDecision {
    fn allow() -> Self {
        Self {
            allowed: true,
            reason: "allowed".into(),
            repair_packet: Vec::new(),
        }
    }

    fn blocked(reason: &str) -> Self {
        Self {
            allowed: false,
            reason: reason.into(),
            repair_packet: vec![reason.into()],
        }
    }
}

/// The signature of a ledger line: over the record as written, without its `mac`.
fn line_mac(key: &[u8; 32], record: &serde_json::Value) -> std::io::Result<String> {
    let bytes = serde_json::to_vec(record).map_err(std::io::Error::other)?;
    Ok(rightkit_fs::digest::hex(&rightkit_crypto::hmac_sha256(
        key, &bytes,
    )))
}

fn signed_record(key: &[u8; 32], line: &str) -> Option<ProjectionRecord> {
    let mut value: serde_json::Value = serde_json::from_str(line).ok()?;
    let mac = value.as_object_mut()?.remove("mac")?;
    if mac.as_str()? != line_mac(key, &value).ok()? {
        return None;
    }
    serde_json::from_value(value).ok()
}

/// The host's ledger secret, kept in its state folder outside every workspace and made on first
/// use. Where it cannot be kept, one for this process: earlier proofs then no longer count.
fn host_key() -> std::io::Result<[u8; 32]> {
    static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    if let Some(key) = KEY.get() {
        return Ok(*key);
    }
    let mut fresh = [0u8; 32];
    rightkit_crypto::random_fill(&mut fresh).map_err(std::io::Error::other)?;
    let path = if cfg!(test) {
        None
    } else {
        rightkit_agent_config::state_root().map(|root| root.join("assurance-broker.key"))
    };
    let key = match path {
        Some(path) => stored_key(&path, fresh).unwrap_or_else(|error| {
            tracing::warn!(%error, "the ledger key could not be kept");
            fresh
        }),
        None => fresh,
    };
    Ok(*KEY.get_or_init(|| key))
}

/// The key in `path`: `fresh` written owner-only if there is none, else the one there.
fn stored_key(path: &std::path::Path, fresh: [u8; 32]) -> std::io::Result<[u8; 32]> {
    use std::io::Write as _;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let options = rightkit_fs::AtomicWriteOptions {
        private: true,
        replace: rightkit_fs::ReplaceMode::NoReplace,
        ..Default::default()
    };
    match rightkit_fs::atomic_write_with_options(path, options, |file| file.write_all(&fresh)) {
        Ok(()) => Ok(fresh),
        Err(rightkit_fs::FsError::AlreadyExists(_)) => fs::read(path)?
            .try_into()
            .map_err(|_| std::io::Error::other("the ledger key file is not 32 bytes")),
        Err(error) => Err(error.into()),
    }
}

fn digest(bytes: &[u8]) -> String {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    hasher.update(bytes);
    format!("sha256:{}", hasher.finalize())
}

fn now() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("unix-ms:{millis}")
}

#[cfg(test)]
mod forged_ledger_tests {
    use super::*;

    #[test]
    fn a_line_torn_off_does_not_take_the_next_one_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broker.jsonl");
        let mut broker = AssuranceBroker::open(&path).unwrap();
        broker
            .begin_task("s", "first", "trace", "request", Vec::new(), Vec::new())
            .unwrap();
        rightkit_fs::append_record(
            &path,
            b"{\"kind\":\"rec",
            rightkit_fs::AppendOptions::default(),
        )
        .unwrap();
        let mut reread = AssuranceBroker::open(&path).unwrap();
        reread
            .begin_task("s", "second", "trace", "request", Vec::new(), Vec::new())
            .unwrap();
        let last = AssuranceBroker::open(&path).unwrap();
        assert_eq!(last.contract().unwrap().task_id, "second");
    }

    #[test]
    fn an_unreadable_ledger_is_an_error_not_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broker.jsonl");
        std::fs::write(&path, [0xffu8, 0xfe, b'\n']).unwrap();
        assert!(AssuranceBroker::open(&path).is_err());
    }

    #[test]
    fn an_empty_repository_scope_allows_no_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broker.jsonl");
        let mut broker = AssuranceBroker::open(&path).unwrap();
        broker
            .begin_task("s", "task", "trace", "request", Vec::new(), Vec::new())
            .unwrap();
        assert!(!broker.safety_gate(&["/etc/hosts".to_string()]).allowed);
    }

    #[test]
    fn a_line_added_by_hand_with_a_fitting_hash_does_not_open_the_gate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broker.jsonl");
        let mut broker = AssuranceBroker::open(&path).unwrap();
        let criterion = CheckSpec {
            criterion_id: "c1".into(),
            critical: true,
            evidence_class: "test".into(),
            operation: "test".into(),
            source_generation_required: false,
            command_pattern_or_test_id: "t".into(),
        };
        broker
            .begin_task("s", "task", "trace", "request", Vec::new(), vec![criterion])
            .unwrap();
        // Every value of the old receipt hash is public.
        let hash = |text: &str| digest(text.as_bytes());
        let issuer = host_issuer();
        let capability = hash(&format!("{issuer}:tool-broker:v1"));
        let (input, output) = (hash("in"), hash("out"));
        let signature = hash(&format!("task/turn/call/{input}/{output}/0/{capability}"));
        let receipt = serde_json::json!({ "kind": "receipt", "receipt": {
            "schema": SCHEMA, "task_id": "task", "turn_id": "turn", "tool_call_id": "call",
            "issuer_id": issuer, "issuer_capability_digest": capability, "tool_class": "shell",
            "operation": "test", "scope": [], "input_digest": input, "output_digest": output,
            "exit_status": 0, "started_at": "unix-ms:1", "completed_at": "unix-ms:2",
            "source_generation_id": null, "signature_or_mac": signature,
            "criterion_ids": ["c1"], "invalidated": false,
        }});
        let line = format!("{receipt}\n");
        rightkit_fs::append_record(
            &path,
            line.as_bytes(),
            rightkit_fs::AppendOptions::default(),
        )
        .unwrap();

        let reread = AssuranceBroker::open(&path).unwrap();
        assert!(reread.contract().is_some());
        assert!(!reread.completion_gate().allowed);
    }
}
