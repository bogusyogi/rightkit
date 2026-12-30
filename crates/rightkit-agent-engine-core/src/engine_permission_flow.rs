use super::*;
use crate::tool_policy::{
    call_only_inserts, is_hard_denial, names_a_new_file, outranks, policy_requests,
    rule_source_label, NOT_STATED,
};

impl SessionEngine {
    /// Does the tool itself declare the argument `key`? Unknown keys pass argument validation, so a
    /// key the tool does not declare is only text from the model and must not satisfy an allow. A
    /// tool whose schema names no arguments, or that has none here (a vendor CLI's own), counts as
    /// declaring it only when it has a statement.
    pub(super) fn declares_argument(&self, tool_name: &str, key: &str) -> bool {
        let schema = self.tools.get(tool_name).map(|tool| tool.input_schema());
        match schema
            .as_ref()
            .and_then(|schema| schema["properties"].as_object())
        {
            Some(properties) if !properties.is_empty() => properties.contains_key(key),
            _ => rightkit_agent_coding_tools::tool_statement::is_stated(tool_name),
        }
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
        let mut arguments = RuleArguments::of(call);
        arguments.respell(&self.workspace_root);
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
        let requests =
            |call: &ToolCall, values: &RuleValues, declares: Option<&dyn Fn(&str) -> bool>| {
                policy_requests(
                    call,
                    self.permission_mode,
                    self.workspace_trust,
                    values,
                    declares,
                )
            };
        // The protected-path and test-file checks never applied to the lists of files that git tools
        // take: staging a test, or taking a secret out of the index, writes neither.
        let lists_git_files = matches!(
            call.name.as_str(),
            "git_write" | "git_diff" | "git_lfs_scan" | "git_lfs_fetch"
        );
        let evaluate = |request: &rightkit_agent_policy::PolicyRequest, path: Option<&str>| {
            let path = path.filter(|_| !lists_git_files);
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
        let read = requests(call, &arguments.read, Some(&declares));
        let mut base: Option<PermissionVerdict> = None;
        for (path, request) in &read {
            let verdict =
                self.test_file_verdict(call, path.as_deref(), evaluate(request, path.as_deref()));
            if base.as_ref().is_none_or(|base| outranks(&verdict, base)) {
                base = Some(verdict);
            }
        }
        // Then with all that a deny looks at. That can only make the decision stricter: a blocked
        // path, or a deny or an ask by an ABAC rule.
        let mut every = requests(call, &arguments.every, None);
        if let Some(shell) = shell_call_of(call) {
            every.extend(requests(&shell, &RuleArguments::of(&shell).every, None));
        }
        let allowed_by_abac = base.as_ref().is_some_and(|base| {
            base.decision == PermissionDecision::Allow && base.policy_source.starts_with("abac:")
        });
        let own_path = extract_path_arg(&call.arguments_json);
        for (path, request) in &every {
            let mut verdict = evaluate(request, path.as_deref());
            let by_abac = verdict.policy_source.starts_with("abac:");
            if !arguments.stated {
                // Nothing is known about what the tool does with its arguments, so doubt asks: when
                // a value other than its `path` looks like a protected file, and when an ABAC allow
                // does not hold for all of them.
                let looks_protected =
                    verdict.policy_source.starts_with("deny-glob:") && *path != own_path;
                let not_covered = allowed_by_abac && !by_abac && !is_hard_denial(&verdict);
                if looks_protected || not_covered {
                    // Bypass never asks: there only the tool's `path` is held to the protected files.
                    if self.permission_mode == PermissionMode::Bypass {
                        continue;
                    }
                    verdict = PermissionVerdict::new(
                        PermissionDecision::Ask,
                        "what this tool does with its arguments is not known",
                        NOT_STATED,
                    );
                }
            }
            // No request above carried the `path` of a tool nothing is stated about, so the
            // test-file protection for it is asked here.
            let own_test = !arguments.stated
                && *path == own_path
                && self
                    .test_file_verdict(call, path.as_deref(), verdict.clone())
                    .policy_source
                    == "test-file:protected";
            let stricter = is_hard_denial(&verdict)
                || own_test
                || verdict.policy_source == NOT_STATED
                || (by_abac && verdict.decision != PermissionDecision::Allow);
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
            Some(kind)
                if self.permission_mode != PermissionMode::Bypass
                    || rightkit_agent_policy::asks_in_bypass(kind) =>
            {
                rightkit_agent_policy::enforce_durable_write_provenance(
                    verdict,
                    kind,
                    &self.content_provenance,
                )
            }
            _ => verdict,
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
            let shell = shell_call_of(call);
            let command = extract_command_arg(&shell.as_ref().unwrap_or(call).arguments_json)
                .unwrap_or_default();
            let dialect = if cfg!(windows) || call.name == "powershell" {
                rightkit_agent_policy::ShellDialect::PowerShell
            } else {
                rightkit_agent_policy::ShellDialect::Posix
            };
            let shell_verdict = engine.evaluate_shell_command_at(
                PermissionMode::AutoSafe,
                self.workspace_trust,
                &command,
                dialect,
                // A scheduled script runs later, in a sandbox of the scheduler that is not checked here.
                self.os_sandbox_enforced && call.name != "schedule_cron",
                // A call with a folder of its own, or a later one, may run elsewhere.
                (call.name != "schedule_cron"
                    && !shell
                        .as_ref()
                        .unwrap_or(call)
                        .arguments_json
                        .contains("\"workdir\""))
                .then_some(self.workspace_root.as_path()),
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
