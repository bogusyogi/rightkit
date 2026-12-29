#[allow(unused_imports)]
use super::*;


/// Policy-aware filesystem lifecycle operations. This extends the existing
/// session-owned receipt/lock service instead of creating a second filesystem
/// abstraction. All path arguments are resolved through the same canonical
/// workspace boundary used by `read_file` and `write_file`.
pub struct FileLifecycleTool;

#[derive(Debug, Clone)]
pub(crate) struct FileOperation {
    pub(crate) operation: String,
    pub(crate) path: Option<String>,
    pub(crate) destination: Option<String>,
    pub(crate) overwrite: bool,
    pub(crate) recursive: bool,
}

impl FileOperation {
    pub(crate) fn parse(value: &Value) -> Result<Self, String> {
        let operation = value
            .get("operation")
            .or_else(|| value.get("action"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Missing required argument: operation".to_string())?
            .to_ascii_lowercase();
        Ok(Self {
            operation,
            path: value
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_string),
            destination: value
                .get("destination")
                .or_else(|| value.get("to"))
                .and_then(Value::as_str)
                .map(str::to_string),
            overwrite: value
                .get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            recursive: value
                .get("recursive")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    pub(crate) fn class(&self) -> CapabilityClass {
        match self.operation.as_str() {
            "stat" => CapabilityClass::ReadFile,
            "trash" | "delete" => CapabilityClass::Destructive,
            _ => CapabilityClass::WriteFile,
        }
    }
}

#[async_trait::async_trait]
impl Tool for FileLifecycleTool {
    fn name(&self) -> &str {
        "file_service"
    }

    fn description(&self) -> &str {
        "Typed workspace filesystem lifecycle: stat, mkdir, copy, move, trash/delete, or conflict-checked batch. Canonical path, symlink, overwrite, receipt, and workspace-boundary checks apply."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["operation"],
            "properties": {
                "operation": { "type": "string", "enum": ["stat", "mkdir", "copy", "move", "trash", "delete", "batch"] },
                "path": { "type": "string" },
                "destination": { "type": "string" },
                "overwrite": { "type": "boolean", "default": false },
                "recursive": { "type": "boolean", "default": false },
                "operations": {
                    "type": "array",
                    "minItems": 1,
                    "items": { "type": "object" }
                }
            }
        })
    }

    fn capability_class_for(&self, args: &Value) -> Option<CapabilityClass> {
        if args
            .get("operation")
            .or_else(|| args.get("action"))
            .and_then(Value::as_str)
            == Some("stat")
        {
            Some(CapabilityClass::ReadFile)
        } else if matches!(
            args.get("operation")
                .or_else(|| args.get("action"))
                .and_then(Value::as_str),
            Some("trash" | "delete")
        ) {
            Some(CapabilityClass::Destructive)
        } else {
            Some(CapabilityClass::WriteFile)
        }
    }

    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        args.get("path")
            .and_then(Value::as_str)
            .and_then(|path| crate::durable_write::repository_policy_kind(Path::new(path)))
            .or_else(|| {
                args.get("destination")
                    .and_then(Value::as_str)
                    .and_then(|path| crate::durable_write::repository_policy_kind(Path::new(path)))
            })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let operation = match FileOperation::parse(&args) {
            Ok(operation) => operation,
            Err(error) => return ToolResult::error(error),
        };
        if operation.operation == "batch" {
            return execute_batch(&args, ctx);
        }
        match execute_one(&operation, ctx) {
            Ok((content, mutations)) => ToolResult::ok(content).with_mutations(mutations),
            Err(error) => ToolResult::error(error),
        }
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

pub(crate) fn execute_batch(args: &Value, ctx: &ToolContext) -> ToolResult {
    let Some(values) = args.get("operations").and_then(Value::as_array) else {
        return ToolResult::error("Batch requires a non-empty 'operations' array.");
    };
    if values.is_empty() {
        return ToolResult::error("Batch requires a non-empty 'operations' array.");
    }
    let mut operations = Vec::with_capacity(values.len());
    for value in values {
        let operation = match FileOperation::parse(value) {
            Ok(operation) if operation.operation != "batch" => operation,
            Ok(_) => return ToolResult::error("Nested batch operations are not supported."),
            Err(error) => return ToolResult::error(format!("Invalid batch operation: {error}")),
        };
        if let Err(error) = preflight(&operation, ctx) {
            return ToolResult::error(format!("Batch preflight failed before mutation: {error}"));
        }
        operations.push(operation);
    }

    // One canonical path participates at most once in a lifecycle batch. This
    // keeps expected preimages stable and makes the whole batch one retry unit.
    let mut targets = std::collections::HashSet::new();
    for operation in &operations {
        for raw in [&operation.path, &operation.destination]
            .into_iter()
            .flatten()
        {
            let path = match crate::read_file::resolve_in_workspace(raw, &ctx.workspace_root) {
                Ok(path) => path,
                Err(error) => return ToolResult::error(error),
            };
            if !targets.insert(path) {
                return ToolResult::error(format!(
                    "Batch preflight failed before mutation: '{}' appears in more than one operation.",
                    raw
                ));
            }
        }
    }

    struct PreparedLifecycleResult {
        batch_index: Option<usize>,
        message: String,
        mutations: Vec<WorkspaceMutation>,
    }

    let mut entries = Vec::new();
    let mut prepared = Vec::with_capacity(operations.len());
    for operation in &operations {
        let raw = operation.path.as_deref().expect("preflight requires path");
        let path = match crate::read_file::resolve_in_workspace(raw, &ctx.workspace_root) {
            Ok(path) => path,
            Err(error) => return ToolResult::error(error),
        };
        match operation.operation.as_str() {
            "stat" => {
                let metadata = match std::fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        return ToolResult::error(format!("stat '{}': {error}", path.display()))
                    }
                };
                prepared.push(PreparedLifecycleResult {
                    batch_index: None,
                    message: serde_json::to_string(&file_stat(&path, &metadata))
                        .unwrap_or_default(),
                    mutations: Vec::new(),
                });
            }
            "mkdir" => {
                let batch_index = entries.len();
                entries.push(MutationBatchEntry::CreateDirectory {
                    intent: MutationIntent::create(&path),
                });
                prepared.push(PreparedLifecycleResult {
                    batch_index: Some(batch_index),
                    message: format!("Created directory '{}'.", path.display()),
                    mutations: vec![WorkspaceMutation {
                        path,
                        kind: WorkspaceMutationKind::Created,
                        previous_content: None,
                    }],
                });
            }
            "copy" | "move" => {
                let destination = match crate::read_file::resolve_in_workspace(
                    operation
                        .destination
                        .as_deref()
                        .expect("preflight destination"),
                    &ctx.workspace_root,
                ) {
                    Ok(destination) => destination,
                    Err(error) => return ToolResult::error(error),
                };
                let expected_source = match ctx.file_service.observe_preimage(&path) {
                    Ok(ExpectedPreimage::Revision(revision)) => revision,
                    Ok(ExpectedPreimage::Missing) => {
                        return ToolResult::error(format!(
                            "Source '{}' disappeared during batch prepare.",
                            path.display()
                        ))
                    }
                    Err(error) => return ToolResult::error(error.to_string()),
                };
                let destination_existed = destination.exists();
                let destination_previous = if destination.is_file() {
                    read_previous_destination(&destination)
                } else {
                    None
                };
                let expected_destination = if destination_existed {
                    match ctx.file_service.current_receipt_revision(&destination) {
                        Ok(revision) => ExpectedPreimage::Revision(revision),
                        Err(error) => return ToolResult::error(error),
                    }
                } else {
                    ExpectedPreimage::Missing
                };
                let batch_index = entries.len();
                if operation.operation == "copy" {
                    let intent = match expected_destination.clone() {
                        ExpectedPreimage::Missing => MutationIntent::create(&destination),
                        ExpectedPreimage::Revision(revision) => {
                            MutationIntent::replace(&destination, revision)
                        }
                    };
                    entries.push(MutationBatchEntry::Copy {
                        source: path.clone(),
                        expected_source,
                        intent,
                    });
                    prepared.push(PreparedLifecycleResult {
                        batch_index: Some(batch_index),
                        message: format!(
                            "Copied '{}' to '{}'.{}",
                            path.display(),
                            destination.display(),
                            undo_note(destination_existed && destination_previous.is_none())
                        ),
                        mutations: vec![WorkspaceMutation {
                            path: destination,
                            kind: if destination_existed {
                                WorkspaceMutationKind::Modified
                            } else {
                                WorkspaceMutationKind::Created
                            },
                            previous_content: destination_previous,
                        }],
                    });
                } else {
                    entries.push(MutationBatchEntry::Move {
                        intent: MutationIntent::move_path(
                            &path,
                            &destination,
                            expected_source,
                            expected_destination,
                        ),
                    });
                    prepared.push(PreparedLifecycleResult {
                        batch_index: Some(batch_index),
                        message: format!(
                            "Moved '{}' to '{}'.{}",
                            path.display(),
                            destination.display(),
                            undo_note(destination_existed && destination_previous.is_none())
                        ),
                        mutations: vec![
                            WorkspaceMutation {
                                path: path.clone(),
                                kind: WorkspaceMutationKind::Deleted,
                                previous_content: None,
                            },
                            WorkspaceMutation {
                                path: destination,
                                kind: WorkspaceMutationKind::Renamed { from: path },
                                previous_content: destination_previous,
                            },
                        ],
                    });
                }
            }
            "trash" | "delete" => {
                let expected = match ctx.file_service.observe_preimage(&path) {
                    Ok(ExpectedPreimage::Revision(revision)) => revision,
                    Ok(ExpectedPreimage::Missing) => {
                        return ToolResult::error(format!(
                            "Path '{}' disappeared during batch prepare.",
                            path.display()
                        ))
                    }
                    Err(error) => return ToolResult::error(error.to_string()),
                };
                let batch_index = entries.len();
                if operation.operation == "trash" {
                    let trash_root = ctx
                        .workspace_root
                        .join(rightkit_agent_config::state_dir_name())
                        .join("trash");
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("item");
                    let nonce = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos();
                    let destination =
                        trash_root.join(format!("{nonce}-{}-{name}", std::process::id()));
                    entries.push(MutationBatchEntry::Trash {
                        intent: MutationIntent::delete(&path, expected),
                        destination: destination.clone(),
                    });
                    prepared.push(PreparedLifecycleResult {
                        batch_index: Some(batch_index),
                        message: json!({"trashed": path, "trashPath": destination}).to_string(),
                        mutations: vec![WorkspaceMutation {
                            path,
                            kind: WorkspaceMutationKind::Deleted,
                            previous_content: None,
                        }],
                    });
                } else {
                    entries.push(MutationBatchEntry::Delete {
                        intent: MutationIntent::delete(&path, expected),
                        recursive: operation.recursive,
                    });
                    prepared.push(PreparedLifecycleResult {
                        batch_index: Some(batch_index),
                        message: format!("Deleted '{}'.", path.display()),
                        mutations: vec![WorkspaceMutation {
                            path,
                            kind: WorkspaceMutationKind::Deleted,
                            previous_content: None,
                        }],
                    });
                }
            }
            other => return ToolResult::error(format!("Unknown filesystem operation '{other}'.")),
        }
    }

    if entries.is_empty() {
        return ToolResult::ok(
            json!({
                "completed": prepared.len(),
                "results": prepared.iter().map(|item| item.message.clone()).collect::<Vec<_>>()
            })
            .to_string(),
        );
    }

    let (receipt, failure) = match ctx
        .file_service
        .write_batch_with_receipts(&ctx.workspace_root, entries)
    {
        Ok(receipt) => (receipt, None),
        Err(failure) => {
            let message = failure.to_string();
            (failure.receipt, Some(message))
        }
    };
    let mut messages = Vec::new();
    let mut mutations = Vec::new();
    for item in &prepared {
        match item.batch_index {
            None => messages.push(item.message.clone()),
            Some(index)
                if receipt
                    .entries
                    .get(index)
                    .is_some_and(|entry| entry.outcome == BatchEntryOutcome::Committed) =>
            {
                messages.push(item.message.clone());
                mutations.extend(item.mutations.clone());
            }
            Some(_) => {}
        }
    }

    if let Some(failure) = failure {
        let exact = serde_json::to_string(&receipt)
            .unwrap_or_else(|_| "<receipt serialization failed>".to_string());
        return ToolResult::error(format!(
            "Batch did not complete: {failure}. Exact mutation receipt: {exact}"
        ))
        .with_mutations(mutations);
    }

    ToolResult::ok(json!({"completed": messages.len(), "results": messages}).to_string())
        .with_mutations(mutations)
}

pub(crate) fn preflight(operation: &FileOperation, ctx: &ToolContext) -> Result<(), String> {
    if !matches!(
        operation.operation.as_str(),
        "stat" | "mkdir" | "copy" | "move" | "trash" | "delete"
    ) {
        return Err(format!(
            "Unknown filesystem operation '{}'.",
            operation.operation
        ));
    }
    let path_raw = operation
        .path
        .as_deref()
        .ok_or_else(|| format!("{} requires 'path'.", operation.operation))?;
    let path = crate::read_file::resolve_in_workspace(path_raw, &ctx.workspace_root)?;
    // Whatever was approved, the folder the session works in is not an entry to remove.
    if matches!(operation.operation.as_str(), "delete" | "trash" | "move")
        && matches!(
            (path.canonicalize(), ctx.workspace_root.canonicalize()),
            (Ok(target), Ok(root)) if target == root
        )
    {
        return Err("The workspace folder itself cannot be deleted, trashed or moved.".to_string());
    }
    check_policy(operation.class(), &path, ctx)?;
    if matches!(operation.operation.as_str(), "copy" | "move") {
        // The source's bytes are read (copy) or relocated (move): a read-denied
        // source must never be duplicated to a readable location.
        crate::read_file::enforce_path_deny(ctx, &path, crate::read_file::PathAccess::Read)?;
    }
    if operation.operation == "mkdir" {
        if path.exists() {
            return Err(format!("Path '{}' already exists.", path.display()));
        }
    } else if !path.exists() {
        return Err(format!("Path '{}' does not exist.", path.display()));
    } else if operation.operation != "stat" {
        reject_symlink(&path)?;
    }
    if matches!(operation.operation.as_str(), "copy" | "move") {
        let destination_raw = operation
            .destination
            .as_deref()
            .ok_or_else(|| format!("{} requires 'destination'.", operation.operation))?;
        let destination =
            crate::read_file::resolve_in_workspace(destination_raw, &ctx.workspace_root)?;
        check_policy(CapabilityClass::WriteFile, &destination, ctx)?;
        if path == destination {
            return Err("Source and destination resolve to the same path.".to_string());
        }
        if path.is_dir() && destination.starts_with(&path) {
            return Err(format!(
                "Destination '{}' may not be inside source directory '{}'.",
                destination.display(),
                path.display()
            ));
        }
        if destination.exists() && !operation.overwrite {
            return Err(format!(
                "Destination '{}' exists; set overwrite=true after reading it.",
                destination.display()
            ));
        }
        if destination.exists() {
            reject_symlink(&destination)?;
            ctx.file_service.require_current_receipt(&destination)?;
        }
    }
    Ok(())
}

pub(crate) fn copy_or_move(
    operation: &FileOperation,
    source: PathBuf,
    ctx: &ToolContext,
) -> Result<(String, Vec<WorkspaceMutation>), String> {
    if !source.exists() {
        return Err(format!("Source '{}' does not exist.", source.display()));
    }
    reject_symlink(&source)?;
    let destination = crate::read_file::resolve_in_workspace(
        operation
            .destination
            .as_deref()
            .expect("preflight destination"),
        &ctx.workspace_root,
    )?;
    reject_symlink(&destination)?;
    let destination_existed = destination.exists();
    let destination_previous = if destination.is_file() {
        read_previous_destination(&destination)
    } else {
        None
    };

    if operation.operation == "copy" {
        let expected_source = match ctx
            .file_service
            .observe_preimage(&source)
            .map_err(|error| error.to_string())?
        {
            ExpectedPreimage::Revision(revision) => revision,
            ExpectedPreimage::Missing => {
                return Err(format!(
                    "Source '{}' disappeared before copy.",
                    source.display()
                ))
            }
        };
        let intent = if destination_existed {
            MutationIntent::replace(
                &destination,
                ctx.file_service.current_receipt_revision(&destination)?,
            )
        } else {
            MutationIntent::create(&destination)
        };
        let receipt = ctx
            .file_service
            .copy_with_intent(&source, expected_source, intent, &ctx.workspace_root)
            .map_err(|error| error.to_string())?;
        Ok((
            format!(
                "Copied '{}' to '{}'.{}{}",
                source.display(),
                destination.display(),
                durability_note(&receipt),
                undo_note(destination_existed && destination_previous.is_none())
            ),
            vec![WorkspaceMutation {
                path: destination,
                kind: if destination_existed {
                    WorkspaceMutationKind::Modified
                } else {
                    WorkspaceMutationKind::Created
                },
                previous_content: destination_previous,
            }],
        ))
    } else {
        let expected_source = match ctx
            .file_service
            .observe_preimage(&source)
            .map_err(|error| error.to_string())?
        {
            ExpectedPreimage::Revision(revision) => revision,
            ExpectedPreimage::Missing => {
                return Err(format!(
                    "Source '{}' disappeared before move.",
                    source.display()
                ))
            }
        };
        let expected_destination = if destination_existed {
            ExpectedPreimage::Revision(ctx.file_service.current_receipt_revision(&destination)?)
        } else {
            ExpectedPreimage::Missing
        };
        let receipt = ctx
            .file_service
            .move_with_intent(MutationIntent::move_path(
                &source,
                &destination,
                expected_source,
                expected_destination,
            ))
            .map_err(|error| error.to_string())?;
        Ok((
            format!(
                "Moved '{}' to '{}'.{}{}",
                source.display(),
                destination.display(),
                durability_note(&receipt),
                undo_note(destination_existed && destination_previous.is_none())
            ),
            vec![
                WorkspaceMutation {
                    path: source.clone(),
                    kind: WorkspaceMutationKind::Deleted,
                    previous_content: None,
                },
                WorkspaceMutation {
                    path: destination,
                    kind: WorkspaceMutationKind::Renamed { from: source },
                    previous_content: destination_previous,
                },
            ],
        ))
    }
}
