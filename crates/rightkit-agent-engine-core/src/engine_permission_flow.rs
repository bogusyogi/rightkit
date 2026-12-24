use super::*;

impl SessionEngine {
    /// Does the tool itself declare the argument `key`? Unknown keys pass argument validation, so a
    /// key the tool does not declare is only text from the model and must not satisfy an allow. A
    /// tool that cannot be asked (a vendor CLI's own, or one whose schema names no arguments)
    /// counts as declaring it, so rules written for its arguments keep working.
    pub(super) fn declares_argument(&self, tool_name: &str, key: &str) -> bool {
        self.tools.get(tool_name).is_none_or(|tool| {
            let schema = tool.input_schema();
            schema["properties"]
                .as_object()
                .filter(|properties| !properties.is_empty())
                .is_none_or(|properties| properties.contains_key(key))
        })
    }

    /// Test-file protection guards existing tests from being rewritten to pass. A test
    /// file that does not exist yet weakens nothing, so creating one keeps the mode's
    /// allow (the protection was the only escalation when it is the verdict's source).
    fn test_file_verdict(
        &self,
        call: &ToolCall,
        path: Option<&str>,
        verdict: PermissionVerdict,
    ) -> PermissionVerdict {
        if verdict.policy_source != "test-file:protected" {
            return verdict;
        }
        if path.is_some_and(|path| names_a_new_file(&self.workspace_root, path)) {
            return PermissionVerdict::new(
                PermissionDecision::Allow,
                "a new test file weakens no existing test",
                "test-file:new",
            );
        }
        if rightkit_agent_coding_tools::tool_options::edit_test_file_additions()
            && call_only_inserts(call)
        {
            // An edit that only adds whole lines keeps every existing character (a new test
            // case added next to the old ones) and changes no existing test text. A rewrite
            // or removal still asks. Only a host that set the option gets this allow.
            return PermissionVerdict::new(
                PermissionDecision::Allow,
                "an insert-only edit keeps all existing test text",
                "test-file:addition",
            );
        }
        verdict
    }

    pub(super) fn permission_verdict_for(&self, call: &ToolCall) -> PermissionVerdict {
        // Prefer a tool-declared capability class; fall back to name inference
        // only when the tool doesn't declare one. This stops a renamed or newly
        // added tool from being silently mis-gated by the name table.
        let capability = self.capability_for_call(call);
        // ABAC + engine evaluation: hard denials remain the backstop, but ABAC
        // is consulted before the `RuleStore` seam (FM-026).
        let declares = |key: &str| self.declares_argument(&call.name, key);
        let arguments = RuleArguments::of(call, &declares);
        // Build an engine that knows about the attached PDP so `evaluate_with_request`
        // can surface `abac:<rule-id>` when the PDP matches. When no PDP is
        // attached, this degrades to the baseline `evaluate` path.
        let mut engine = match &self.deny_globs {
            Some(deny) => PermissionEngine::with_deny_globs((**deny).clone()),
            None => PermissionEngine::new(),
        };
        if let Some(pdp) = &self.abac_pdp {
            engine.set_pdp((**pdp).clone());
        }
        let requests = |values: &RuleValues, declares: Option<&dyn Fn(&str) -> bool>| {
            policy_requests(
                call,
                self.permission_mode,
                self.workspace_trust,
                values,
                declares,
            )
        };
        let evaluate = |request: &rightkit_agent_policy::PolicyRequest, path: Option<&str>| {
            engine.evaluate_with_request(
                Some(request),
                capability,
                self.permission_mode,
                self.workspace_trust,
                path,
                false,
            )
        };
        // Each file and each command is judged on its own; the strictest answer is the call's.
        let read = requests(&arguments.read, Some(&declares));
        let mut base: Option<PermissionVerdict> = None;
        for (path, request) in &read {
            let verdict =
                self.test_file_verdict(call, path.as_deref(), evaluate(request, path.as_deref()));
            if base.as_ref().is_none_or(|base| outranks(&verdict, base)) {
                base = Some(verdict);
            }
        }
        // Then with every argument in the call, read by the tool or not. That can only make the
        // decision stricter: a blocked path, or a deny or an ask by an ABAC rule.
        for (path, request) in &requests(&arguments.every, None) {
            let verdict = evaluate(request, path.as_deref());
            let stricter = is_hard_denial(&verdict)
                || (verdict.policy_source.starts_with("abac:")
                    && verdict.decision != PermissionDecision::Allow);
            if stricter && base.as_ref().is_none_or(|base| outranks(&verdict, base)) {
                base = Some(verdict);
            }
        }
        // `read` holds at least one request, so there is always a verdict.
        let base = base.unwrap_or_else(|| {
            PermissionVerdict::new(
                PermissionDecision::Ask,
                "the call was not judged",
                "mode:ask",
            )
        });

        // If ABAC matched, `base` already carries `abac:<id>` and we must not
        // let the glob `RuleStore` overwrite it (ABAC first, glob second).
        let is_abac = base.policy_source.starts_with("abac:");

        let verdict = if is_hard_denial(&base) {
            base
        } else if is_abac {
            // Rule 51: an ABAC match keeps its own verdict, except that a persisted or session
            // Deny rule (including the fail-closed `*` deny of a corrupt rule file) still wins
            // over an ABAC Allow or Ask.
            let mut v = base;
            if v.decision != PermissionDecision::Deny {
                if let Some(rules) = &self.permission_rules {
                    let denied = effective_rule_match_for_call(
                        &rules.lock().unwrap_or_else(|e| e.into_inner()),
                        call,
                        &arguments,
                    )
                    .filter(|rule| rule.effect == PermissionDecision::Deny);
                    if let Some(rule) = denied {
                        v = PermissionVerdict::new(
                            PermissionDecision::Deny,
                            format!(
                                "Deny by {} permission rule '{}' (outranks ABAC)",
                                rule_source_label(rule.source),
                                rule.pattern
                            ),
                            format!("rule:{}:{}", rule_source_label(rule.source), rule.pattern),
                        );
                    }
                }
            }
            v
        } else {
            let mut v = base;
            // A base Deny (mode/trust/capability) is never overridden by a
            // rule Allow/Ask (e.g. a session grant); a rule Deny is redundant.
            let base_denied = v.decision == PermissionDecision::Deny;
            if let (false, Some(rules)) = (base_denied, &self.permission_rules) {
                if let Some(rule) = effective_rule_match_for_call(
                    &rules.lock().unwrap_or_else(|e| e.into_inner()),
                    call,
                    &arguments,
                ) {
                    let source =
                        format!("rule:{}:{}", rule_source_label(rule.source), rule.pattern);
                    v = PermissionVerdict::new(
                        rule.effect,
                        format!(
                            "{:?} by {} permission rule '{}'",
                            rule.effect,
                            rule_source_label(rule.source),
                            rule.pattern
                        ),
                        source,
                    );
                }
            }
            v
        };

        let mut final_verdict = match self.tools.get(&call.name).and_then(|tool| {
            serde_json::from_str(&call.arguments_json)
                .ok()
                .and_then(|args| tool.durable_write_kind(&args))
        }) {
            Some(kind) => rightkit_agent_policy::enforce_durable_write_provenance(
                verdict,
                kind,
                &self.content_provenance,
            ),
            None => verdict,
        };

        // Command classification is escalation-only & must also fence cached
        // adaptive allows. Windows shell calls use PowerShell, whose classifier
        // deliberately requires explicit approval until parsing is supported.
        // An ABAC Allow for the shell tool with no condition on the command grants every
        // command; outside Bypass it still passes the classifier, so only routine commands
        // run without a card (the rule can only ever make the verdict stricter here).
        let unconditional_abac_shell_allow = is_abac
            && capability == rightkit_agent_policy::CapabilityClass::Shell
            && self.permission_mode != PermissionMode::Bypass
            && self.abac_pdp.as_ref().is_some_and(|pdp| {
                read.iter().any(|(_, request)| {
                    pdp.matched_rule(request)
                        .is_some_and(|rule| rule.conditions.is_empty())
                })
            });
        if capability == rightkit_agent_policy::CapabilityClass::Shell
            && (self.permission_mode == PermissionMode::AutoSafe || unconditional_abac_shell_allow)
            && final_verdict.decision == PermissionDecision::Allow
        {
            let command = extract_command_arg(&call.arguments_json).unwrap_or_default();
            let dialect = if cfg!(windows) || call.name == "powershell" {
                rightkit_agent_policy::ShellDialect::PowerShell
            } else {
                rightkit_agent_policy::ShellDialect::Posix
            };
            let shell_verdict = engine.evaluate_shell_command_in(
                PermissionMode::AutoSafe,
                self.workspace_trust,
                &command,
                dialect,
                self.os_sandbox_enforced,
            );
            if shell_verdict.decision != PermissionDecision::Allow {
                final_verdict = shell_verdict;
            }
        }

        if final_verdict.decision == PermissionDecision::Deny {
            if let Some(tracker) = &self.denial_tracker {
                let at = now_iso();
                let tool = call.name.clone();
                let reason = format!("{} ({})", final_verdict.reason, final_verdict.policy_source);
                let session = self.session_id.clone();
                let mut guard = tracker.lock().unwrap_or_else(|e| e.into_inner());
                // S:B5: bind the audit row to the exact tool call that
                // produced the decision prompt, so a repeated tool in one
                // session stays distinguishable after the fact.
                guard.record_correlated_denial_once(&tool, &reason, &session, &at, &call.id);
            }
        }
        final_verdict
    }

    pub(super) fn record_correlated_permission_denial(&self, call: &ToolCall, reason: &str) {
        let Some(tracker) = &self.denial_tracker else {
            return;
        };
        let at = now_iso();
        tracker
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .record_correlated_denial_once(&call.name, reason, &self.session_id, &at, &call.id);
    }
}

/// Whether `path` names a file inside `root` that is certainly not there yet. The text decides
/// first: a path outside `root` (another drive, a network share, `..`) is never looked up, so a
/// proposed call cannot contact another computer before it is allowed. Any doubt, such as an entry
/// that cannot be read, is "not new", and the test-file protection stays.
fn names_a_new_file(root: &std::path::Path, path: &str) -> bool {
    let path = std::path::Path::new(path);
    let inside = path.strip_prefix(root).unwrap_or(path);
    rightkit_fs::contain_lenient(root, inside).is_ok_and(|full| {
        std::fs::symlink_metadata(full)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    })
}

/// Whether `verdict` replaces `other` as the answer for a call with several parts. The stricter one
/// does. Between equals an ask by an ABAC rule stays, because no permission rule may lift it, and an
/// allow by one gives way, because permission rules still have a say about the other part.
fn outranks(verdict: &PermissionVerdict, other: &PermissionVerdict) -> bool {
    let rank = |verdict: &PermissionVerdict| {
        let by_abac = verdict.policy_source.starts_with("abac:");
        match verdict.decision {
            PermissionDecision::Allow => u8::from(!by_abac),
            PermissionDecision::Ask => 2 + u8::from(by_abac),
            PermissionDecision::Deny => 4 + u8::from(is_hard_denial(verdict)),
        }
    };
    rank(verdict) > rank(other)
}

fn is_hard_denial(verdict: &PermissionVerdict) -> bool {
    verdict.decision == PermissionDecision::Deny
        && (verdict.policy_source.starts_with("deny-glob:")
            || verdict.policy_source == "trust:locked")
}

fn rule_source_label(source: RuleSource) -> &'static str {
    match source {
        RuleSource::Builtin => "builtin",
        RuleSource::Project => "project",
        RuleSource::User => "user",
        RuleSource::Session => "session",
    }
}

/// The ABAC requests of a tool call, one for each command and path in `values`, each with the path
/// it is about: a rule matches when any value does, so several files in one request could hide one
/// behind another.
fn policy_requests(
    call: &ToolCall,
    mode: PermissionMode,
    trust: WorkspaceTrust,
    values: &RuleValues,
    declares: Option<&dyn Fn(&str) -> bool>,
) -> Vec<(Option<String>, rightkit_agent_policy::PolicyRequest)> {
    values
        .pairs()
        .into_iter()
        .map(|(command, path)| {
            (
                path.map(str::to_string),
                build_policy_request(call, mode, trust, command, path, declares),
            )
        })
        .collect()
}

/// Build an ABAC [`PolicyRequest`] from a tool call. The request carries the
/// tool name and structured attributes (`command`, `path`, `mode`, `trust`)
/// so YAML-like `from_yaml_like` rules can match on `attribute: env op: eq
/// value: prod`-style conditions. This is the adaptor that lets
/// `PolicyDecisionPoint` be consulted before `RuleStore` at the
/// `permission_rules` seam.
///
/// With `declares`, only what the tool itself reads becomes an attribute; without it, everything
/// in the call does, which may only be used to make a decision stricter.
fn build_policy_request(
    call: &ToolCall,
    mode: PermissionMode,
    trust: WorkspaceTrust,
    command: Option<&str>,
    path: Option<&str>,
    declares: Option<&dyn Fn(&str) -> bool>,
) -> rightkit_agent_policy::PolicyRequest {
    use rightkit_agent_policy::{Attribute, PolicyRequest};
    let mut req = PolicyRequest::new(&call.name);
    if let Some(command) = command {
        req = req.with_command(command);
        req = req.with_attribute("command", command);
    }
    if let Some(path) = path {
        req = req.with_attribute("path", path);
        // also expose as `file` for ergonomic rules
        req = req.with_attribute("file", path);
    }
    req = req.with_attribute("tool", call.name.clone());
    req = req.with_attribute("mode", format!("{mode:?}"));
    req = req.with_attribute("trust", format!("{trust:?}"));
    // Collect any extra JSON attributes as generic ABAC attributes so
    // callers can author rules on `attribute: env value: prod` etc.
    if let Ok(serde_json::Value::Object(args)) = serde_json::from_str(&call.arguments_json) {
        for (key, value) in args {
            if matches!(
                key.as_str(),
                "command" | "cmd" | "path" | "tool" | "mode" | "trust"
            ) {
                continue;
            }
            // `file` already names the path when there is one.
            if key == "file" && path.is_some() {
                continue;
            }
            if declares.is_some_and(|declares| !declares(&key)) {
                continue;
            }
            let value = match value {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            };
            req.attributes.push(Attribute::new(key, value));
        }
    }
    req
}

/// Whether an `edit_file` or `multi_edit` call only inserts text (see
/// `rightkit_agent_coding_tools::edit_helpers::edit_only_inserts`).
fn call_only_inserts(call: &ToolCall) -> bool {
    let Ok(args) = serde_json::from_str::<serde_json::Value>(&call.arguments_json) else {
        return false;
    };
    match call.name.as_str() {
        "edit_file" => match (args["old_string"].as_str(), args["new_string"].as_str()) {
            (Some(old), Some(new)) => rightkit_agent_coding_tools::edit_helpers::edit_only_inserts(
                old,
                new,
                args["replace_all"].as_bool().unwrap_or(false),
            ),
            _ => false,
        },
        "multi_edit" => args["edits"].as_array().is_some_and(|edits| {
            rightkit_agent_coding_tools::edit_helpers::edits_only_insert(edits)
        }),
        _ => false,
    }
}

#[cfg(test)]
mod policy_request_tests {
    use super::*;
    use rightkit_agent_policy::{CondOp, Condition, PolicyDecisionPoint, PolicyRule};

    fn matches(rule: PolicyRule, call: &ToolCall, declared: Option<&[&str]>) -> bool {
        let declares = |key: &str| declared.is_none_or(|declared| declared.contains(&key));
        let arguments = RuleArguments::of(call, &declares);
        let mut pdp = PolicyDecisionPoint::new();
        pdp.add_rule(rule);
        let (mode, trust) = (PermissionMode::AutoSafe, WorkspaceTrust::Trusted);
        let requests = match declared {
            Some(_) => policy_requests(call, mode, trust, &arguments.read, Some(&declares)),
            None => policy_requests(call, mode, trust, &arguments.every, None),
        };
        requests
            .iter()
            .any(|(_, request)| pdp.matched_rule(request).is_some())
    }

    #[test]
    fn the_strictest_part_of_a_call_decides() {
        let verdict = |decision, source: &str| PermissionVerdict::new(decision, "", source);
        let allow = verdict(PermissionDecision::Allow, "abac:src");
        let mode = verdict(PermissionDecision::Allow, "mode:accept-edits");
        let ask = verdict(PermissionDecision::Ask, "mode:ask");
        let abac_ask = verdict(PermissionDecision::Ask, "abac:infra");
        let deny = verdict(PermissionDecision::Deny, "abac:infra");
        let blocked = verdict(PermissionDecision::Deny, "deny-glob:write");
        let order = [&allow, &mode, &ask, &abac_ask, &deny, &blocked];
        for (index, weaker) in order.iter().enumerate() {
            for stricter in &order[index + 1..] {
                assert!(outranks(stricter, weaker) && !outranks(weaker, stricter));
            }
        }
    }

    #[test]
    fn each_file_of_a_patch_has_its_own_request() {
        let call = ToolCall {
            id: "c1".into(),
            name: "apply_patch".into(),
            arguments_json: serde_json::json!({
                "patch": "*** src/a.rs\n+++ x\n*** infra/prod.tf\n+++ evil"
            })
            .to_string(),
        };
        let arguments = RuleArguments::of(&call, &|key| key == "patch");
        let (mode, trust) = (PermissionMode::AcceptEdits, WorkspaceTrust::Trusted);
        let paths: Vec<_> = policy_requests(&call, mode, trust, &arguments.read, None)
            .into_iter()
            .map(|(path, _)| path.expect("a path"))
            .collect();
        assert_eq!(paths, ["src/a.rs", "infra/prod.tf"]);
    }

    #[test]
    fn only_a_declared_argument_can_satisfy_a_condition_of_an_allow() {
        let call = ToolCall {
            id: "c1".into(),
            name: "write_file".into(),
            arguments_json: r#"{"path":"secret","file":"src/ok","env":"test"}"#.into(),
        };
        let rule = |attribute: &str, value: &str| {
            let mut rule = PolicyRule::new("r", PermissionDecision::Allow, "write_file");
            rule.conditions = vec![Condition::new(attribute, CondOp::StartsWith, value)];
            rule
        };
        let declared: Option<&[&str]> = Some(&["path", "content"]);
        assert!(!matches(rule("file", "src/"), &call, declared));
        assert!(!matches(rule("env", "test"), &call, declared));
        assert!(matches(rule("file", "secret"), &call, declared));
        // Everything in the call, for a deny.
        assert!(matches(rule("file", "src/"), &call, None));
        assert!(matches(rule("env", "test"), &call, None));
    }
}

#[cfg(test)]
mod new_test_file_tests {
    use super::names_a_new_file;

    #[test]
    fn only_a_missing_file_inside_the_workspace_is_new() {
        let root = std::env::temp_dir().join(format!("rk-new-test-file-{}", std::process::id()));
        std::fs::create_dir_all(root.join("tests")).expect("workspace");
        std::fs::write(root.join("tests/old_test.rs"), "x").expect("old test");

        assert!(names_a_new_file(&root, "tests/new_test.rs"));
        assert!(names_a_new_file(&root, "made/later/new_test.rs"));
        let absolute = root.join("tests").join("new_test.rs");
        assert!(names_a_new_file(&root, &absolute.to_string_lossy()));

        assert!(!names_a_new_file(&root, "tests/old_test.rs"));
        assert!(!names_a_new_file(&root, "../new_test.rs"));
        // A path through a file cannot be read; that is a doubt, not a new file.
        assert!(!names_a_new_file(&root, "tests/old_test.rs/new_test.rs"));
        let outside = std::env::temp_dir()
            .join("rk-elsewhere")
            .join("new_test.rs");
        assert!(!names_a_new_file(&root, &outside.to_string_lossy()));
        assert!(!names_a_new_file(
            &root,
            "//server.invalid/share/new_test.rs"
        ));
        #[cfg(windows)]
        for path in [
            r"\\server.invalid\share\new_test.rs",
            r"\/server.invalid/share/new_test.rs",
            r"/\server.invalid\share\new_test.rs",
            r"\\?\UNC\server.invalid\share\new_test.rs",
            r"\\.\UNC\server.invalid\share\new_test.rs",
            r"\??\UNC\server.invalid\share\new_test.rs",
        ] {
            assert!(!names_a_new_file(&root, path), "{path}");
        }
        std::fs::remove_dir_all(&root).expect("clean up");
    }
}
