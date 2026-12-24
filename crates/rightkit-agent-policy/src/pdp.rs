use crate::decision_log::DecisionLog;
use crate::deny_globs::starts_at_the_top;
use crate::types::PermissionDecision;
use crate::workspace_trust_gate::WorkspaceTrustGate;

/// A key-value attribute attached to a policy request or subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub key: String,
    pub value: String,
}

impl Attribute {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

/// A request to evaluate against ABAC policy.
#[derive(Debug, Clone)]
pub struct PolicyRequest {
    pub tool: String,
    pub command: Option<String>,
    pub attributes: Vec<Attribute>,
}

impl PolicyRequest {
    pub fn new(tool: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            command: None,
            attributes: Vec::new(),
        }
    }

    pub fn with_command(mut self, cmd: impl Into<String>) -> Self {
        self.command = Some(cmd.into());
        self
    }

    pub fn with_attribute(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes.push(Attribute::new(key, value));
        self
    }

    pub fn with_attributes(mut self, attrs: Vec<Attribute>) -> Self {
        self.attributes.extend(attrs);
        self
    }

    /// Another way to write the request's `path` (absolute, or relative to the workspace). Only a
    /// Deny rule's `path` and `file` conditions look at it, and at an absolute one only a condition
    /// with an absolute value; a `contains` value must also start with the workspace, the part before
    /// a relative spelling of the same request.
    pub fn with_path_spelling(self, spelling: impl Into<String>) -> Self {
        self.with_attribute(PATH_SPELLING, spelling)
    }
}

const PATH_SPELLING: &str = "path.spelling";

fn is_path_attribute(key: &str) -> bool {
    matches!(key, "path" | "file")
}

/// A written path as the disk opens it. A folder keeps its closing slash, and nothing left is `.`.
fn opened_path(path: &str) -> String {
    let mut opened = crate::deny_globs::opened_spelling(path);
    if opened.is_empty() {
        opened.push('.');
    }
    let folder = path.ends_with('/') || (cfg!(windows) && path.ends_with('\\'));
    if folder && !opened.ends_with('/') {
        opened.push('/');
    }
    opened
}

/// A rule's path value as an opened path is written: `./src/` names `src/`.
fn opened_value(value: &str) -> String {
    let value = if cfg!(windows) {
        value.replace('\\', "/")
    } else {
        value.to_string()
    };
    match value.strip_prefix("./") {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        _ => value,
    }
}

/// Operator for matching attributes in conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondOp {
    Eq,
    NotEq,
    Contains,
    StartsWith,
    StartsWithAny,
    In,
}

/// A condition to match against request attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub attribute: String,
    pub op: CondOp,
    pub value: String,
}

impl Condition {
    pub fn new(attribute: impl Into<String>, op: CondOp, value: impl Into<String>) -> Self {
        Self {
            attribute: attribute.into(),
            op,
            value: value.into(),
        }
    }

    fn matches(&self, attributes: &[Attribute]) -> bool {
        let attr_values = attributes
            .iter()
            .filter(|attribute| attribute.key == self.attribute)
            .map(|attribute| attribute.value.as_str())
            .collect::<Vec<_>>();

        if attr_values.is_empty() {
            return false;
        }
        match self.op {
            CondOp::Eq => attr_values.iter().any(|value| *value == self.value),
            CondOp::NotEq => attr_values.iter().all(|value| *value != self.value),
            CondOp::Contains => attr_values.iter().any(|value| value.contains(&self.value)),
            CondOp::StartsWith => attr_values
                .iter()
                .any(|value| value.starts_with(&self.value)),
            CondOp::StartsWithAny => attr_values.iter().any(|value| {
                self.value.split(',').map(str::trim).any(|prefix| {
                    *value == prefix
                        || value
                            .strip_prefix(prefix)
                            .is_some_and(|suffix| suffix.starts_with('/'))
                })
            }),
            CondOp::In => {
                let values: Vec<&str> = self.value.split(',').map(|s| s.trim()).collect();
                attr_values.iter().any(|value| values.contains(value))
            }
        }
    }
}

/// A policy rule matching a tool with conditions and a decision effect.
#[derive(Debug, Clone)]
pub struct PolicyRule {
    pub id: String,
    pub effect: PermissionDecision,
    pub tool_match: String,
    pub conditions: Vec<Condition>,
    /// Optional precedence metadata for adapters that need to preserve a
    /// host policy's exception-capable deny semantics in one PDP pass.
    pub exception_capable: bool,
}

impl PolicyRule {
    pub fn new(
        id: impl Into<String>,
        effect: PermissionDecision,
        tool_match: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            effect,
            tool_match: tool_match.into(),
            conditions: Vec::new(),
            exception_capable: false,
        }
    }

    pub fn with_condition(mut self, cond: Condition) -> Self {
        self.conditions.push(cond);
        self
    }

    pub fn with_exception_capable(mut self, exception_capable: bool) -> Self {
        self.exception_capable = exception_capable;
        self
    }

    fn matches(&self, req: &PolicyRequest) -> bool {
        if !tool_matches(&self.tool_match, &req.tool) {
            return false;
        }

        if self.conditions.is_empty() {
            return true;
        }

        let written = self.conditions.iter().all(|c| c.matches(&req.attributes));
        match self.effect {
            PermissionDecision::Allow => written && self.holds_as_opened(req),
            PermissionDecision::Deny => written || self.matches_respelled_path(req),
            PermissionDecision::Ask => written,
        }
    }

    /// An allow on a path must also hold for the file the disk opens: `src/../x` starts with
    /// `src/` and opens `x`. Only narrows what the written path already matched.
    fn holds_as_opened(&self, req: &PolicyRequest) -> bool {
        let paths: Vec<&str> = req
            .attributes
            .iter()
            .filter(|attribute| is_path_attribute(&attribute.key))
            .map(|attribute| attribute.value.as_str())
            .collect();
        // Also a copy of the path under another name, such as `destination`.
        let names_a_path = |attribute: &Attribute| {
            is_path_attribute(&attribute.key) || paths.contains(&attribute.value.as_str())
        };
        let opened: Vec<Attribute> = req
            .attributes
            .iter()
            .map(|attribute| {
                let mut copy = attribute.clone();
                if names_a_path(attribute) {
                    copy.value = opened_path(&attribute.value);
                }
                copy
            })
            .collect();
        self.conditions.iter().all(|condition| {
            let mut condition = condition.clone();
            if req
                .attributes
                .iter()
                .any(|attribute| attribute.key == condition.attribute && names_a_path(attribute))
            {
                condition.value = match condition.op {
                    CondOp::In | CondOp::StartsWithAny => condition
                        .value
                        .split(',')
                        .map(|item| opened_value(item.trim()))
                        .collect::<Vec<_>>()
                        .join(","),
                    _ => opened_value(&condition.value),
                };
            }
            condition.matches(&opened)
        })
    }

    /// A deny on a path holds however the path is written: `.`/`..`/`//`/`\`, any letter case, and
    /// the request's other spellings. Only widens what [`Self::matches`] already found.
    fn matches_respelled_path(&self, req: &PolicyRequest) -> bool {
        self.conditions.iter().all(|condition| {
            if !is_path_attribute(&condition.attribute) {
                return condition.matches(&req.attributes);
            }
            let has_path = req
                .attributes
                .iter()
                .any(|attribute| attribute.key == condition.attribute);
            let value = condition.value.to_lowercase().replace('\\', "/");
            // The folders above the workspace are no part of what a relative value names, nor of
            // what `contains` names: `/private/` is a folder anywhere in the workspace.
            let contains = condition.op == CondOp::Contains;
            let from_the_top = match condition.op {
                CondOp::In | CondOp::StartsWithAny => {
                    value.split(',').any(|item| starts_at_the_top(item.trim()))
                }
                _ => starts_at_the_top(&value),
            };
            // A `contains` value that starts with the workspace names a place in it, written in full.
            // The workspace is what stands before a relative spelling in the absolute one.
            let names_the_workspace = |full: &str| {
                let full = full.to_lowercase().replace('\\', "/");
                contains
                    && req.attributes.iter().any(|relative| {
                        (is_path_attribute(&relative.key) || relative.key == PATH_SPELLING)
                            && !starts_at_the_top(&relative.value)
                            && full
                                .strip_suffix(&relative.value.to_lowercase().replace('\\', "/"))
                                .and_then(|head| head.strip_suffix('/'))
                                .filter(|workspace| !workspace.is_empty())
                                .and_then(|workspace| value.strip_prefix(workspace))
                                .is_some_and(|below| below.is_empty() || below.starts_with('/'))
                    })
            };
            let spellings: Vec<Attribute> = req
                .attributes
                .iter()
                .filter(|attribute| {
                    has_path
                        && (attribute.key == condition.attribute
                            || (attribute.key == PATH_SPELLING
                                && ((from_the_top && !contains)
                                    || !starts_at_the_top(&attribute.value)
                                    || names_the_workspace(&attribute.value))))
                })
                .flat_map(|attribute| {
                    [
                        Some(attribute.value.clone()),
                        Some(crate::deny_globs::collapse_dots(&attribute.value)),
                        crate::deny_globs::collapse_dots_as_named(&attribute.value),
                    ]
                    .into_iter()
                    .flatten()
                })
                .map(|value| {
                    let mut value = value.to_lowercase();
                    if contains && !starts_at_the_top(&value) {
                        value.insert(0, '/');
                    }
                    Attribute::new(condition.attribute.clone(), value)
                })
                .collect();
            Condition::new(condition.attribute.clone(), condition.op, value).matches(&spellings)
        })
    }
}

/// Complete result of one PDP pass. Matching IDs are returned in stable
/// identifier order while decision still follows deny/allow/ask precedence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub decision: PermissionDecision,
    pub matched_rule_ids: Vec<String>,
    pub rejected_rule_ids: Vec<String>,
    pub rule_id: Option<String>,
}

fn tool_matches(pattern: &str, tool: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    // Tool names are case-insensitive so a rule written `Bash` still matches `bash`.
    // `Bash` is the shell tool's other name (the permission rules and `denial_tracking` already
    // treat them as one), so an ABAC rule written for either matches the `shell` tool (POL-12).
    let alias = |name: String| {
        if name == "bash" {
            "shell".to_string()
        } else {
            name
        }
    };
    let pattern = alias(pattern.to_ascii_lowercase());
    let tool = alias(tool.to_ascii_lowercase());
    if pattern == tool {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix("*") {
        return tool.starts_with(prefix);
    }
    false
}

/// Policy Decision Point (PDP): evaluates requests against ABAC rules.
///
/// The PDP uses a first-match-wins strategy: the first rule whose tool and
/// conditions match determines the decision. If no rules match, the default
/// is `PermissionDecision::Ask`.
#[derive(Debug, Clone)]
pub struct PolicyDecisionPoint {
    rules: Vec<PolicyRule>,
}

impl PolicyDecisionPoint {
    /// Create a new empty PDP.
    pub fn new() -> Self {
        Self { rules: Vec::new() }
    }

    /// Add a rule to the PDP.
    pub fn add_rule(&mut self, rule: PolicyRule) {
        self.rules.push(rule);
    }

    /// Evaluate a request against all rules and return the decision.
    ///
    /// Returns the effect of the first matching rule, or `PermissionDecision::Ask`
    /// if no rules match.
    pub fn evaluate(&self, req: &PolicyRequest) -> PermissionDecision {
        for rule in &self.rules {
            if rule.matches(req) {
                return rule.effect;
            }
        }
        PermissionDecision::Ask
    }

    /// Return the first matching rule for a request, if any.
    ///
    /// First-match-wins: the first rule whose tool and conditions match is
    /// returned. Used to surface `policy_source: "abac:<rule-id>"` in the
    /// permission verdict without losing the rule identity.
    pub fn matched_rule(&self, req: &PolicyRequest) -> Option<&PolicyRule> {
        self.rules.iter().find(|r| r.matches(req))
    }

    /// Evaluate and return the decision together with the matched rule id.
    ///
    /// Returns `None` when no rule matches (caller should fall through to
    /// `RuleStore` / mode policy). When a rule matches, returns
    /// `(decision, rule_id)` so the caller can log `policy_source: "abac:<id>"`.
    pub fn evaluate_with_rule(&self, req: &PolicyRequest) -> Option<(PermissionDecision, String)> {
        self.matched_rule(req).map(|r| (r.effect, r.id.clone()))
    }

    /// Evaluate all matching rules once, retaining stable-ID evidence and
    /// Legion-compatible exception precedence for embedded adapters.
    pub fn evaluate_with_evidence(&self, req: &PolicyRequest) -> PolicyEvaluation {
        let mut matched: Vec<&PolicyRule> =
            self.rules.iter().filter(|rule| rule.matches(req)).collect();
        matched.sort_by(|left, right| left.id.cmp(&right.id));
        let matched_rule_ids = matched
            .iter()
            .map(|rule| rule.id.clone())
            .collect::<Vec<_>>();
        let denied = matched
            .iter()
            .copied()
            .filter(|rule| rule.effect == PermissionDecision::Deny)
            .collect::<Vec<_>>();
        let allowed = matched
            .iter()
            .copied()
            .filter(|rule| rule.effect == PermissionDecision::Allow)
            .collect::<Vec<_>>();
        let exception_present = req.attributes.iter().any(|attribute| {
            attribute.key == "exception" && attribute.value.eq_ignore_ascii_case("true")
        });
        let terminal_denied = denied
            .iter()
            .copied()
            .filter(|rule| !rule.exception_capable || !exception_present)
            .collect::<Vec<_>>();
        let eligible = matched
            .iter()
            .copied()
            .filter(|rule| {
                !(rule.effect == PermissionDecision::Deny
                    && rule.exception_capable
                    && exception_present)
            })
            .collect::<Vec<_>>();
        let rejected_rule_ids = denied
            .iter()
            .map(|rule| rule.id.clone())
            .collect::<Vec<_>>();
        let selected = if !terminal_denied.is_empty() {
            terminal_denied.first().copied()
        } else if let Some(rule) = allowed.first().copied() {
            Some(rule)
        } else {
            eligible.first().copied()
        };
        let decision = match selected {
            Some(rule) if rule.effect == PermissionDecision::Deny => PermissionDecision::Deny,
            Some(rule) if rule.effect == PermissionDecision::Allow => PermissionDecision::Allow,
            Some(_) => PermissionDecision::Ask,
            None => PermissionDecision::Ask,
        };
        PolicyEvaluation {
            decision,
            matched_rule_ids,
            rejected_rule_ids,
            rule_id: selected.map(|rule| rule.id.clone()),
        }
    }

    /// Evaluate a request with the workspace trust gate (ENG-89) consulted
    /// first, and every resulting decision appended to `log` with rule
    /// attribution (ENG-93).
    ///
    /// The trust gate check runs *before*, and independently of, the ABAC
    /// rule evaluation and any containment routing performed elsewhere in
    /// the engine: an untrusted/unknown/revoked workspace short-circuits to
    /// `Deny` without consulting `self.rules` at all, because no agent tool
    /// — not even a read-only one covered by an `Allow` rule — may run
    /// until the user makes an explicit trust decision. Once the workspace
    /// is trusted, evaluation proceeds through the normal
    /// [`Self::evaluate_with_evidence`] path.
    ///
    /// `workspace_id` identifies the workspace the request runs in;
    /// `timestamp_ms` is caller-supplied since this crate performs no I/O
    /// and cannot read the clock itself.
    pub fn evaluate_gated(
        &self,
        req: &PolicyRequest,
        workspace_id: &str,
        gate: &WorkspaceTrustGate,
        log: &mut DecisionLog,
        timestamp_ms: u64,
    ) -> PolicyEvaluation {
        let gate_outcome = gate.check(workspace_id);
        if !gate_outcome.allowed {
            log.append(
                timestamp_ms,
                PermissionDecision::Deny,
                gate_outcome.rule_id.clone(),
                req.tool.clone(),
                vec![("workspace".to_string(), workspace_id.to_string())],
            );
            return PolicyEvaluation {
                decision: PermissionDecision::Deny,
                matched_rule_ids: Vec::new(),
                rejected_rule_ids: Vec::new(),
                rule_id: Some(gate_outcome.rule_id),
            };
        }

        let evaluation = self.evaluate_with_evidence(req);
        let attribution = evaluation
            .rule_id
            .clone()
            .unwrap_or_else(|| "default:ask".to_string());
        log.append(
            timestamp_ms,
            evaluation.decision,
            attribution,
            req.tool.clone(),
            vec![("workspace".to_string(), workspace_id.to_string())],
        );
        evaluation
    }

    /// Number of rules in this PDP.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// Whether the PDP has no rules.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Parse a simple YAML-like format and build a PDP.
    ///
    /// Format:
    /// ```text
    /// rules:
    ///   - id: rule1
    ///     effect: allow
    ///     tool: Read
    ///     conditions:
    ///       attribute: env
    ///       op: eq
    ///       value: prod
    /// ```
    ///
    /// Lines starting with `#` are comments. Hand-rolled parser, no external deps.
    ///
    /// Strict (audit 2026-11-05 round 2, M1): every line must be one of the
    /// keys above. An unknown or misspelt key, a malformed `- id:` line, a
    /// rule without `effect:`, a key given twice in one rule, a repeated rule
    /// id and a text with no rule at all are errors, because skipping any of
    /// them loads a rule that grants more than its author wrote.
    pub fn from_yaml_like(text: &str) -> Result<Self, String> {
        let mut pdp = PolicyDecisionPoint::new();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| {
                let trimmed = l.trim();
                !trimmed.is_empty() && !trimmed.starts_with('#')
            })
            .collect();

        let mut seen_ids: Vec<String> = Vec::new();
        let mut seen_rules_header = false;
        let mut idx = 0;
        while idx < lines.len() {
            let line = lines[idx].trim();

            if line.starts_with("- id:") {
                let id = line.strip_prefix("- id:").unwrap_or("").trim().to_string();
                idx += 1;

                let mut effect: Option<PermissionDecision> = None;
                let mut tool_match: Option<String> = None;
                let mut conditions = Vec::new();

                while idx < lines.len() {
                    let l = lines[idx].trim();

                    if l.starts_with("- id:") {
                        break;
                    }
                    if l.starts_with('-') {
                        return Err(format!(
                            "rule '{id}': malformed line '{l}' (a rule starts with `- id: <name>`)"
                        ));
                    }

                    if l.starts_with("effect:") {
                        if effect.is_some() {
                            return Err(format!("rule '{id}': `effect:` is given twice"));
                        }
                        let e = l
                            .strip_prefix("effect:")
                            .unwrap_or("")
                            .trim()
                            .to_lowercase();
                        effect = Some(match e.as_str() {
                            "allow" => PermissionDecision::Allow,
                            "deny" => PermissionDecision::Deny,
                            "ask" => PermissionDecision::Ask,
                            // Audit 2026-11-05 policy M1/M2: a typo must not
                            // silently weaken a rule (a misspelt `deny`
                            // became `ask`).
                            other => {
                                return Err(format!(
                                    "rule '{id}': unknown effect '{other}' (expected allow, deny or ask)"
                                ))
                            }
                        });
                    } else if l.starts_with("tool:") {
                        if tool_match.is_some() {
                            return Err(format!("rule '{id}': `tool:` is given twice"));
                        }
                        tool_match = Some(l.strip_prefix("tool:").unwrap_or("").trim().to_string());
                    } else if let Some(rest) = l.strip_prefix("conditions:") {
                        if !rest.trim().is_empty() {
                            return Err(format!(
                                "rule '{id}': `conditions:` takes no inline value; list `attribute:`, `op:` and `value:` lines under it"
                            ));
                        }
                    } else if l.starts_with("attribute:") {
                        let attr = l
                            .strip_prefix("attribute:")
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        idx += 1;

                        // Audit 2026-11-05 policy M1: an unknown or missing
                        // operator used to become `Eq`, so a deny written
                        // with `op: starts_with` matched only the exact
                        // value. Refuse the policy instead.
                        let l_op = lines.get(idx).map(|l| l.trim()).unwrap_or("");
                        let Some(op_str) = l_op.strip_prefix("op:") else {
                            return Err(format!(
                                "rule '{id}': attribute '{attr}' must be followed by an `op:` line"
                            ));
                        };
                        let op = match op_str.trim().to_lowercase().as_str() {
                            "eq" => CondOp::Eq,
                            "noteq" => CondOp::NotEq,
                            "contains" => CondOp::Contains,
                            "startswith" => CondOp::StartsWith,
                            "startswithany" => CondOp::StartsWithAny,
                            "in" => CondOp::In,
                            other => {
                                return Err(format!(
                                    "rule '{id}': unknown condition op '{other}' (expected eq, noteq, contains, startswith, startswithany or in)"
                                ))
                            }
                        };
                        idx += 1;
                        let l_val = lines.get(idx).map(|l| l.trim()).unwrap_or("");
                        let Some(value) = l_val.strip_prefix("value:") else {
                            return Err(format!(
                                "rule '{id}': attribute '{attr}' must be followed by a `value:` line"
                            ));
                        };
                        let value = value.trim().to_string();

                        if attr.is_empty() {
                            return Err(format!("rule '{id}': `attribute:` has no name"));
                        }
                        conditions.push(Condition::new(attr, op, value));
                    } else {
                        // A misspelt key (`atribute:`, `efect:`) used to be
                        // skipped, so the rule lost a condition or its effect.
                        return Err(format!(
                            "rule '{id}': unknown line '{l}' (expected effect:, tool:, conditions:, attribute:, op: or value:)"
                        ));
                    }

                    idx += 1;
                }

                // Audit 2026-11-05 policy M2: a rule missing its id or tool
                // used to vanish while the load still succeeded.
                if id.is_empty() {
                    return Err("a rule has an empty `- id:`".to_string());
                }
                if seen_ids.iter().any(|seen| seen == &id) {
                    return Err(format!("rule id '{id}' is used twice"));
                }
                let Some(effect) = effect else {
                    return Err(format!("rule '{id}' has no `effect:` line"));
                };
                let tool_match = tool_match.unwrap_or_default();
                if tool_match.is_empty() {
                    return Err(format!("rule '{id}' has no `tool:` line"));
                }
                let mut rule = PolicyRule::new(id.clone(), effect, tool_match);
                for cond in conditions {
                    rule = rule.with_condition(cond);
                }
                pdp.add_rule(rule);
                seen_ids.push(id);
            } else if let Some(rest) = line.strip_prefix("rules:") {
                if seen_rules_header || !pdp.is_empty() || !rest.trim().is_empty() {
                    return Err(format!(
                        "malformed line '{line}' (`rules:` appears once, first, with the rules listed under it)"
                    ));
                }
                seen_rules_header = true;
                idx += 1;
            } else {
                // Anything outside a rule (`-id: r2`, `-  id: r2`, a key
                // before the first rule, flow-style YAML) is not understood.
                return Err(format!(
                    "malformed line '{line}' (expected `rules:` or `- id: <name>`)"
                ));
            }
        }

        // A policy with no rules enforces nothing, which is never what a
        // written policy file means (real YAML in flow style, for example).
        if pdp.is_empty() {
            return Err(
                "the policy has no rules (each rule starts with `- id: <name>`)".to_string(),
            );
        }
        Ok(pdp)
    }

    /// The deny-all policy installed when a configured ABAC policy exists but
    /// cannot be read or parsed (audit 2026-11-05 round 2, M2).
    ///
    /// Every tool call is denied, except a call whose `path` is one of
    /// `recovery_paths` (the file to fix): that one is `Ask`, so the user can
    /// approve the agent reading or repairing the broken policy instead of
    /// being locked out. The deny rule's id carries the source, the error and
    /// the fix, so every denial tells the user which file to correct and that
    /// the policy is loaded only when a session starts.
    pub fn fail_closed(
        source: &str,
        error: &str,
        fix_target: &str,
        recovery_paths: &[String],
    ) -> Self {
        let mut pdp = PolicyDecisionPoint::new();
        for (index, path) in recovery_paths
            .iter()
            .map(|path| path.trim())
            .filter(|path| !path.is_empty())
            .enumerate()
        {
            // File tools only: the generic `path` attribute is read from any tool's arguments, so a rule on "*"
            // would let a `shell` call that merely carries a `path` argument ask instead of being denied.
            for tool in RECOVERY_FILE_TOOLS {
                pdp.add_rule(
                    PolicyRule::new(
                        format!("{POLICY_INVALID_RULE_PREFIX}-recovery-{index}: approve each read or edit of {path} to repair the policy"),
                        PermissionDecision::Ask,
                        *tool,
                    )
                    .with_condition(Condition::new("path", CondOp::Eq, path)),
                );
            }
        }
        let hint = fail_closed_hint()
            .map(|hint| format!(" {hint}"))
            .unwrap_or_default();
        pdp.add_rule(PolicyRule::new(
            format!(
                "{POLICY_INVALID_RULE_PREFIX}: {source} could not be loaded ({error}); every tool call is denied. Fix {fix_target}, then start a new session (the policy is read only when a session starts).{hint}"
            ),
            PermissionDecision::Deny,
            "*",
        ));
        pdp
    }
}

static FAIL_CLOSED_HINT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Set a host hint that [`PolicyDecisionPoint::fail_closed`] appends to the deny rule's text,
/// after one space (for example ``Run `myapp doctor` to check it``; write its own closing
/// punctuation, none is added). Unset, the text ends at "...starts)." Call once at startup;
/// returns `false` (and changes nothing) if a hint was already set or `hint` is empty.
pub fn set_fail_closed_hint(hint: &str) -> bool {
    !hint.is_empty() && FAIL_CLOSED_HINT.set(hint.to_string()).is_ok()
}

/// The host hint in effect, if any.
pub fn fail_closed_hint() -> Option<&'static str> {
    FAIL_CLOSED_HINT.get().map(String::as_str)
}

/// The only tools a broken-policy recovery rule may ask for.
const RECOVERY_FILE_TOOLS: &[&str] = &["read_file", "edit_file", "write_file", "multi_edit"];

/// Rule-id prefix of the policy [`PolicyDecisionPoint::fail_closed`] builds.
pub const POLICY_INVALID_RULE_PREFIX: &str = "policy-invalid";

impl Default for PolicyDecisionPoint {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "pdp_tests.rs"]
mod pdp_tests;

#[cfg(test)]
mod gated_tests {
    use super::*;
    use crate::decision_log::DecisionLog;
    use crate::workspace_trust_gate::{TrustGateState, WorkspaceTrustGate};

    #[test]
    fn a_path_deny_holds_for_every_spelling_and_an_allow_for_none_new() {
        let rule = |effect, op, value: &str| {
            PolicyRule::new("r", effect, "read_file")
                .with_condition(Condition::new("path", op, value))
        };
        let read = |path: &str| PolicyRequest::new("read_file").with_attribute("path", path);
        let deny = rule(PermissionDecision::Deny, CondOp::StartsWith, "secrets/");
        let allow = rule(PermissionDecision::Allow, CondOp::StartsWith, "secrets/");
        for path in [
            "./secrets/x",
            "Secrets/x",
            "src/../secrets//x",
            "secrets\\x",
        ] {
            assert!(deny.matches(&read(path)), "{path}");
            assert!(!allow.matches(&read(path)), "{path}");
        }
        let absolute = read("/ws/secrets/x").with_path_spelling("secrets/x");
        assert!(deny.matches(&absolute));
        assert!(!allow.matches(&absolute));
        assert!(!deny.matches(&read("public/x")));
        // A spelling alone is not a path.
        assert!(!deny.matches(&PolicyRequest::new("read_file").with_path_spelling("secrets/x")));
    }

    #[test]
    fn an_absolute_spelling_is_compared_only_with_an_absolute_value() {
        let deny = |op, value: &str| {
            PolicyRule::new("r", PermissionDecision::Deny, "read_file")
                .with_condition(Condition::new("path", op, value))
        };
        let read = |path: &str, spelling: &str| {
            PolicyRequest::new("read_file")
                .with_attribute("path", path)
                .with_path_spelling(spelling)
        };
        let main = read("src/main.rs", "/private/tmp/app/src/main.rs");
        assert!(!deny(CondOp::Contains, "private/").matches(&main));
        assert!(deny(CondOp::StartsWith, "/private/tmp/app/src/").matches(&main));
        let key = read("secrets/key", "C:/app/secrets/key");
        assert!(deny(CondOp::StartsWith, "C:\\app\\secrets\\").matches(&key));
    }

    #[test]
    fn a_contains_deny_does_not_count_the_folders_above_the_workspace() {
        let deny = |value: &str| {
            PolicyRule::new("r", PermissionDecision::Deny, "read_file")
                .with_condition(Condition::new("path", CondOp::Contains, value))
        };
        let read = |path: &str| PolicyRequest::new("read_file").with_attribute("path", path);
        let main = read("src/main.rs").with_path_spelling("/private/tmp/app/src/main.rs");
        assert!(!deny("/private/").matches(&main));
        // A folder at the top of the workspace, written relative.
        assert!(deny("/private/").matches(&read("private/key")));
        // A value written in full still finds a path written in full.
        let full = read("/private/tmp/app/src/main.rs").with_path_spelling("src/main.rs");
        assert!(deny("/private/tmp/app/").matches(&full));
    }

    #[test]
    fn an_allow_on_a_path_covers_only_what_the_disk_opens() {
        let allow = |key: &str, op, value: &str| {
            PolicyRule::new("r", PermissionDecision::Allow, "read_file")
                .with_condition(Condition::new(key, op, value))
        };
        let read = |path: &str| PolicyRequest::new("read_file").with_attribute("path", path);
        let src = allow("path", CondOp::StartsWith, "src/");
        assert!(!src.matches(&read("src/../secrets/key")));
        assert!(!allow("path", CondOp::NotEq, "secrets/key").matches(&read("./secrets/key")));
        let copy = read("src/../secrets/key").with_attribute("destination", "src/../secrets/key");
        assert!(!allow("destination", CondOp::StartsWith, "src/").matches(&copy));
        #[cfg(not(windows))]
        assert!(!allow("path", CondOp::StartsWith, "x").matches(&read("x\\y/../secrets/key")));
        // Ordinary paths are allowed as before.
        for path in ["src/a.rs", "src/", "src/./a.rs"] {
            assert!(src.matches(&read(path)), "{path}");
        }
        assert!(allow("path", CondOp::StartsWith, "./src/").matches(&read("./src/a.rs")));
        assert!(allow("path", CondOp::Eq, ".").matches(&read(".")));
    }

    #[test]
    fn a_contains_deny_written_with_the_workspace_finds_the_relative_call() {
        let deny = |value: &str| {
            PolicyRule::new("r", PermissionDecision::Deny, "read_file")
                .with_condition(Condition::new("path", CondOp::Contains, value))
        };
        let read = |path: &str| PolicyRequest::new("read_file").with_attribute("path", path);
        let plain = read("secrets/key").with_path_spelling("/ws/secrets/key");
        let crooked = read("src/../secrets/key")
            .with_path_spelling("secrets/key")
            .with_path_spelling("/ws/secrets/key");
        for request in [&plain, &crooked] {
            assert!(deny("/ws/secrets/").matches(request));
            assert!(!deny("/other/secrets/").matches(request));
            assert!(!deny("/ws-2/").matches(request));
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn a_backslash_in_a_name_cannot_dodge_an_abac_path_deny() {
        let deny = PolicyRule::new("r", PermissionDecision::Deny, "read_file")
            .with_condition(Condition::new("path", CondOp::StartsWith, "secrets/"));
        let read = PolicyRequest::new("read_file").with_attribute("path", "x\\y/../secrets/key");
        assert!(deny.matches(&read));
    }

    #[test]
    fn unknown_workspace_blocks_before_rules_are_consulted() {
        let mut pdp = PolicyDecisionPoint::new();
        pdp.add_rule(PolicyRule::new(
            "allow-read",
            PermissionDecision::Allow,
            "Read",
        ));
        let gate = WorkspaceTrustGate::new();
        let mut log = DecisionLog::new();

        let req = PolicyRequest::new("Read");
        let evaluation = pdp.evaluate_gated(&req, "ws-1", &gate, &mut log, 100);

        assert_eq!(evaluation.decision, PermissionDecision::Deny);
        assert_eq!(
            evaluation.rule_id.as_deref(),
            Some("workspace-trust-gate:unknown")
        );
        assert_eq!(log.len(), 1);
        assert_eq!(
            log.entries()[0].rule_attribution,
            "workspace-trust-gate:unknown"
        );
        assert_eq!(log.entries()[0].decision, PermissionDecision::Deny);
    }

    #[test]
    fn trusted_workspace_falls_through_to_rules() {
        let mut pdp = PolicyDecisionPoint::new();
        pdp.add_rule(PolicyRule::new(
            "allow-read",
            PermissionDecision::Allow,
            "Read",
        ));
        let mut gate = WorkspaceTrustGate::new();
        gate.record_decision("ws-1", TrustGateState::Trusted);
        let mut log = DecisionLog::new();

        let req = PolicyRequest::new("Read");
        let evaluation = pdp.evaluate_gated(&req, "ws-1", &gate, &mut log, 100);

        assert_eq!(evaluation.decision, PermissionDecision::Allow);
        assert_eq!(evaluation.rule_id.as_deref(), Some("allow-read"));
        assert_eq!(log.entries()[0].rule_attribution, "allow-read");
        assert_eq!(log.entries()[0].decision, PermissionDecision::Allow);
    }

    #[test]
    fn revoked_trust_reblocks_gated_evaluation() {
        let mut pdp = PolicyDecisionPoint::new();
        pdp.add_rule(PolicyRule::new(
            "allow-read",
            PermissionDecision::Allow,
            "Read",
        ));
        let mut gate = WorkspaceTrustGate::new();
        gate.record_decision("ws-1", TrustGateState::Trusted);
        let mut log = DecisionLog::new();
        let req = PolicyRequest::new("Read");

        assert_eq!(
            pdp.evaluate_gated(&req, "ws-1", &gate, &mut log, 1)
                .decision,
            PermissionDecision::Allow
        );

        gate.revoke("ws-1");
        let evaluation = pdp.evaluate_gated(&req, "ws-1", &gate, &mut log, 2);
        assert_eq!(evaluation.decision, PermissionDecision::Deny);
        assert_eq!(
            evaluation.rule_id.as_deref(),
            Some("workspace-trust-gate:revoked")
        );
    }

    #[test]
    fn denied_evaluation_logs_deny_with_rule_attribution() {
        let mut pdp = PolicyDecisionPoint::new();
        pdp.add_rule(PolicyRule::new(
            "deny-shell",
            PermissionDecision::Deny,
            "Bash",
        ));
        let mut gate = WorkspaceTrustGate::new();
        gate.record_decision("ws-1", TrustGateState::Trusted);
        let mut log = DecisionLog::new();

        let req = PolicyRequest::new("Bash");
        let evaluation = pdp.evaluate_gated(&req, "ws-1", &gate, &mut log, 5);

        assert_eq!(evaluation.decision, PermissionDecision::Deny);
        assert_eq!(log.entries()[0].rule_attribution, "deny-shell");
        assert_eq!(log.entries()[0].decision, PermissionDecision::Deny);
    }

    #[test]
    fn gated_log_never_carries_secret_context() {
        let pdp = PolicyDecisionPoint::new();
        let gate = WorkspaceTrustGate::new();
        let mut log = DecisionLog::new();
        let req = PolicyRequest::new("Read").with_attribute("note", "kept-out-of-the-log");
        pdp.evaluate_gated(&req, "token=abc123", &gate, &mut log, 1);
        let mut trusted = WorkspaceTrustGate::new();
        trusted.record_decision("token=abc123", TrustGateState::Trusted);
        pdp.evaluate_gated(&req, "token=abc123", &trusted, &mut log, 2);
        // The workspace id itself is stored verbatim under a safe key; nothing
        // else from the request may reach the log, on either path.
        assert_eq!(log.len(), 2);
        for entry in log.entries() {
            assert_eq!(
                entry.context,
                vec![("workspace".to_string(), "token=abc123".to_string())]
            );
        }
    }
}
