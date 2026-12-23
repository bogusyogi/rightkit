// Reviewed results of the pure rules among the new entry points.
import assert from "node:assert/strict";

export async function checkRules(load) {
  let rules = 0;
  let cases = 0;
  const eq = (actual, expected) => {
    assert.deepStrictEqual(actual, expected);
    cases += 1;
  };
  const entry = async (subpath) => {
    const mod = await load(`./components/${subpath}`);
    rules += 1;
    return mod;
  };

  {
    const m = await entry("workbench/references/referencePresentation");
    eq(m.referenceIconName("change_set"), "diff");
    eq(m.referenceIconName("something_new"), "attachment");
    eq(m.referenceHumanSize(512), "512 B");
    eq(m.referenceHumanSize(1536), "1.5 KB");
    eq(m.referenceHumanSize(undefined), null);
    eq(m.isSafeLinkDestination({ kind: "external_link", destination: "mailto:team@example.com" }), true);
    eq(m.isSafeLinkDestination({ kind: "repository", destination: "mailto:team@example.com" }), false);
    eq(m.isSafeLinkDestination({ kind: "external_link", destination: "javascript:alert(1)" }), false);
  }
  {
    const m = await entry("runtime/runtimeTabs");
    eq(m.runtimeLabel("room"), "Review Room");
    eq(m.runtimeLabel("memory"), "Memory");
  }
  {
    const m = await entry("runtime/recipeRules");
    const recipe = { recipe: { settings: {}, requiredToolsets: ["web"] } };
    eq(m.recipeToolset(recipe, "default"), "web");
    eq(m.recipeToolset({ recipe: { settings: {}, requiredToolsets: [] } }, "default"), "default");
    eq(m.recipeActionState("run:42"), { busy: true, rendering: false, running: true, scheduling: false });
    eq(m.canScheduleRecipe(recipe, { cronExpr: "0 9 * * 1" }, false), true);
    eq(m.canScheduleRecipe(recipe, { cronExpr: "   " }, false), false);
  }
  {
    const m = await entry("runtime/specs/coverage");
    const spec = {
      userStories: [{ id: "US1", title: "Export a report" }],
      functionalRequirements: [{ id: "FR1", text: "Write CSV" }],
      successCriteria: [],
    };
    const task = {
      id: "T1",
      description: "Add CSV writer",
      storyId: "US1",
      requirementIds: [],
      successCriterionIds: [],
      evidenceIds: ["E1"],
    };
    const rows = m.buildSpecCoverageRows(spec, [task], null);
    eq(
      rows.map((row) => [row.id, row.kind, row.mappedTasks, row.evidence, row.status]),
      [
        ["US1", "story", 1, 1, "covered"],
        ["FR1", "requirement", 0, 0, "missing"],
        ["T1", "task", 1, 1, "covered"],
      ],
    );
    eq(m.coverageTotals(rows), { covered: 2, partial: 0 });
  }
  {
    const m = await entry("workbench/turnDerivations");
    eq(
      m.promptCacheUsage([
        { $kind: "usageUpdated", promptTokens: 100, cacheReadTokens: 40 },
        { $kind: "promptCacheBreak", reason: "tools changed", expected: false, tokensLost: 30, turn: 2 },
        { $kind: "usageUpdated", promptTokens: 150 },
      ]),
      {
        promptTokens: 150,
        cacheReadTokens: 0,
        lastBreak: { reason: "tools changed", expected: false, tokensLost: 30, turn: 2 },
      },
    );
    eq(
      m.transcriptGroupMetadata({ kind: "user", id: "g1", message: { id: "m2" } }, [{ id: "m1" }, { id: "m2" }]),
      { messageId: "m2", messageIndex: 1 },
    );
  }
  {
    const m = await entry("workbench/planEditing");
    const draft = m.parseEditablePlan("Plan:\n1. Read config\n2. Run tests\nDone.");
    eq(draft, {
      intro: "Plan:",
      steps: [
        { id: "step-0-read-config", text: "Read config" },
        { id: "step-1-run-tests", text: "Run tests" },
      ],
      outro: "Done.",
    });
    eq(m.movePlanStep(draft, "step-1-run-tests", -1).steps.map((s) => s.text), ["Run tests", "Read config"]);
    eq(m.movePlanStep(draft, "step-0-read-config", -1), draft);
    eq(m.updatePlanStep(draft, "step-0-read-config", "Read settings").steps[0].text, "Read settings");
    eq(m.deletePlanStep(draft, "step-0-read-config").steps.map((s) => s.text), ["Run tests"]);
    eq(m.parseEditablePlan("  ").steps, []);
  }
  {
    const m = await entry("workbench/runPlacement");
    const messages = [
      { id: "a", $kind: "user", content: "retry" },
      { id: "b", $kind: "assistant", content: "retry" },
      { id: "c", $kind: "user", content: "retry" },
    ];
    const earlier = { prompt: "retry", laterSamePrompts: 1 };
    const latest = { prompt: "retry", laterSamePrompts: 0 };
    eq([...m.placeRunsOnMessages([earlier, latest], messages)], [["a", earlier], ["c", latest]]);
    eq(m.placeRunsOnMessages([{ prompt: "retry", laterSamePrompts: 2 }], messages).size, 0);
  }
  {
    const m = await entry("workbench/sessionRules");
    eq(m.queuedMessageSteers(true, { attachments: [], references: null }), true);
    eq(m.queuedMessageSteers(true, { attachments: [{}] }), false);
    eq(m.describeExecutionTarget("local", " "), null);
    eq(m.describeExecutionTarget("local", "ws-1"), { backend: "local", workspaceId: "ws-1", label: "ws-1" });
    eq(m.describeExecutionTarget("docker"), { backend: "docker", workspaceId: null, label: "docker" });
  }
  {
    const m = await entry("workbench/taskState");
    eq(m.taskStateKind(1), "active");
    eq(m.taskStateKind("toString"), "unknown");
    eq(m.countTasks([{ state: "Merged" }, { state: 3 }, { state: "escalated" }, { state: null }]), {
      open: 0,
      active: 0,
      blocked: 1,
      done: 2,
      failed: 0,
      unknown: 1,
    });
  }
  {
    const m = await entry("runtime/specs/derivations");
    const specs = [{ id: "s1" }, { id: "s2" }];
    eq(m.selectSpecBinding(specs, null, "s2", "s2"), {
      selected: specs[1],
      selectedIsBound: true,
      hasSessionBinding: true,
    });
    eq(m.specCompletionGate({ canComplete: true, warningCount: 4, warnings: [1, 2, 3, 4], blockers: [] }), {
      tone: "warnings",
      findings: [1, 2, 3],
    });
    eq(m.specCompletionGate({ canComplete: false, warningCount: 0, warnings: [], blockers: ["b"] }), {
      tone: "blocked",
      findings: ["b"],
    });
    eq(
      m.constitutionVerdictCounts([{ verdict: "violation" }, { verdict: "overridden" }, { verdict: "violation" }]),
      { violations: 2, overrides: 1 },
    );
    eq(m.clarifyRows({ questions: [{ id: "q1", sourceId: "FR1", question: "Which format?" }] }), [
      { id: "q1", label: "FR1", detail: "Which format?" },
    ]);
    eq(m.planRows({ tasks: [{ id: "T1", description: "Add writer" }] }), [
      { id: "T1", label: "T1", detail: "Add writer" },
    ]);
    eq(
      m.openChecklistRows({
        items: [
          { id: "c1", status: "done", detail: "x" },
          { id: "c2", status: "todo", detail: "y" },
        ],
      }),
      [{ id: "c2", label: "todo", detail: "y" }],
    );
    eq(m.implementRow({ accepted: false, dryRun: true, prompt: "\nBuild it\nmore" }, "none"), {
      id: "implement",
      label: "dry-run",
      detail: "Build it",
    });
    eq(m.specOpPending("plan:s1", "plan", "s1"), true);
    eq(m.canCreateSpec({ description: "  " }, null), false);
    eq(m.canAddSpecTask({ description: "Write docs" }, false), true);
    eq(m.canRecordConstitutionDecision({ rule: "No mocks" }, true), false);
    eq(m.specEvidenceState({ verdictPassed: false, shippable: true }), "failed");
    eq(m.specEvidenceState({ shippable: true }), "shippable");
    eq(m.specEvidenceState({}), "open");
  }
  {
    const m = await entry("runtime/finetuningFraction");
    eq(m.finetuningFraction({ qualifyingRecords: 25, threshold: 100 }), 0.25);
    eq(m.finetuningFraction({ qualifyingRecords: 25, threshold: 0 }), 0);
  }
  {
    const m = await entry("runtime/harnessRadar");
    const same = { projectName: "alpha", status: "unchanged" };
    const changed = { projectName: "beta", status: "changed" };
    eq(
      m.deriveHarnessRadar({
        capabilities: ["hooks", "skills"],
        capabilityMap: { hooks: 3 },
        validations: [],
        changes: [same, changed],
      }),
      {
        capabilityEntries: [
          { capability: "hooks", count: 3 },
          { capability: "skills", count: 0 },
        ],
        primaryValidation: undefined,
        actionableChanges: [changed],
        changesByProject: new Map([
          ["alpha", same],
          ["beta", changed],
        ]),
      },
    );
  }
  {
    const m = await entry("runtime/observationCounts");
    eq(m.countObservationsBySpan([{ spanId: "a" }, { spanId: "b" }, { spanId: "a" }]), { a: 2, b: 1 });
    eq(m.countObservationsBySpan([]), {});
  }
  {
    const m = await entry("workbench/calendarDay");
    eq(m.calendarDayOffset(new Date(2026, 0, 1, 23, 59), new Date(2026, 0, 2, 0, 1)), 1);
    eq(m.calendarDayOffset(new Date(2026, 0, 2, 0, 1), new Date(2026, 0, 2, 23, 59)), 0);
  }
  {
    const m = await entry("runtime/reviewRoom");
    eq(m.FINDING_GROUPS.map((group) => group.status), [
      "Open",
      "ExitProposed",
      "Recontested",
      "Folded",
      "Refuted",
    ]);
    eq(m.isTerminalFinding({ status: "Refuted" }), true);
    eq(m.isTerminalFinding({ status: "Recontested" }), false);
    eq(m.receiptAnchor({ kind: "file_line", locator: "src/a.ts:4" }, 0), "room-receipt-file_line-0-src-a-ts-4");
    eq(m.isCouncilJoinLink("http://127.0.0.1:4100/join/abc_1"), true);
    eq(m.isCouncilJoinLink("http://example.com:4100/join/abc_1"), false);
    eq(m.isCouncilJoinLink("http://127.0.0.1:4100/join/abc_1?x=1"), false);
  }
  {
    const m = await entry("workbench/stepBuckets");
    eq(m.formatStepDuration(0), null);
    eq(m.formatStepDuration(200), "<1s");
    eq(m.formatStepDuration(65_000), "1m 05s");
    eq(m.formatStepDuration(3_720_000), "1h 02m");
    const call = (id, name, path) => ({ id, name, argumentsJson: JSON.stringify({ path }) });
    const buckets = m.bucketSteps({
      toolCalls: [call("1", "edit_file", "a.ts"), call("2", "read_file", "a.ts"), call("3", "write_file", "a.ts")],
      toolResults: [{ toolCallId: "1", isError: true }],
    });
    eq(
      buckets.map((b) => [b.kind, b.count, b.failed, b.editedFiles, b.duration]),
      [
        ["explore", 1, 0, 0, null],
        ["edit", 2, 1, 1, null],
      ],
    );
  }
  {
    const m = await entry("workbench/transcriptParsing");
    eq(m.parseEditedFilePath('{"file_path":"src/a.ts"}'), "src/a.ts");
    eq(m.parseEditedFilePath("not json"), null);
    eq(m.countDiffStats("--- a/x\n+++ b/x\n@@ -1 +1,2 @@\n-old\n+new\n+more"), { additions: 2, deletions: 1 });
    eq(m.parseToolArguments('{"path":"a","n":2,"o":{"k":1}}'), [
      { key: "path", value: "a" },
      { key: "n", value: "2" },
      { key: "o", value: '{"k":1}' },
    ]);
    eq(m.parseToolArguments("ls -la"), [{ key: "raw", value: "ls -la" }]);
    eq(m.parseToolArguments(" "), []);
    eq(m.extractStdout("Ran:\n```sh\nhello\n```"), "hello");
    eq(m.extractExitCode("exit code: 2"), 2);
    eq(m.extractExitCode("all good"), null);
    const collector = m.createEditedFileCollector();
    collector.callStarted({ id: "c1", name: "edit_file", argumentsJson: '{"path":"a.ts"}' });
    eq(collector.resultAdded({ toolCallId: "c1", summary: "```diff\n@@ -1 +1 @@\n-a\n+b\n```" }), true);
    eq(collector.take(), [{ filePath: "a.ts", additions: 1, deletions: 1, diff: "@@ -1 +1 @@\n-a\n+b" }]);
    eq(collector.take(), []);
    eq(m.splitFencedCodeBlocks("Run:\n```sh\nls\n```"), [
      { kind: "text", text: "Run:\n" },
      { kind: "code", language: "sh", code: "ls\n" },
    ]);
    const image = "[image-block]\npath: shots/a.png\ndata_url: data:image/png;base64,AA==";
    eq(m.isImageBlock(image), true);
    eq(m.parseImageBlock(image), {
      dataUrl: "data:image/png;base64,AA==",
      path: "shots/a.png",
      dimensions: "",
      size: "",
    });
    const message = { id: "m1", $kind: "user", content: "hi" };
    eq(m.sameBubbleProps({ message }, { message: { ...message } }), true);
    eq(m.sameBubbleProps({ message }, { message: { ...message, content: "bye" } }), false);
    eq(m.editedFileTotals([{ additions: 2 }, { additions: 1, deletions: 4 }]), { additions: 3, deletions: 4 });
  }
  {
    const m = await entry("runtime/runtimeUtils");
    eq(m.formatIsoTime("soon"), "soon");
    eq(m.formatScheduleAdminAuditAt("soon"), "soon");
    eq(m.formatEpochMinute(0), new Date(0).toLocaleString());
    eq(m.isRecipeBooleanChecked(" YES "), true);
    eq(m.isRecipeBooleanChecked("0"), false);
    eq(m.parseRecipeParamsDraft('{"n":3,"x":null}'), { n: "3", x: "" });
    eq(m.parseRecipeParamsDraft("[1]"), {});
    eq(m.recipeParameterValue({ key: "k", default: "d" }, {}), "d");
    eq(m.recipeParamsDraftWithValue("", "k", "v"), '{\n  "k": "v"\n}');
    eq(m.recipeVerdictClass("block"), "border-danger/40 text-danger");
    eq(m.phaseLabel("userStory"), "User Story");
    eq(m.formatScheduleLastClaimed(null), "Last claimed: never");
    eq(m.formatScheduleNextDue({ nextDueError: "bad cron" }), "Next due unavailable: bad cron");
    eq(m.formatScheduleNextDue({}), "Next due: none found");
    eq(m.formatScheduleRun(null), "No run history");
    eq(m.formatScheduleAdminAuditDetails({}), "no details");
    eq(m.formatScheduleAdminAuditDetails({ details: { mode: "agent", paused: false, skillCount: 0 } }), "agent / active / 0 skills");
    eq(m.formatScheduleRunContext({ toolset: "web", resourceLimits: { cpu: 2 } }), "agent - toolset web - limits 2 cpu");
    eq(m.formatScheduleRunResourceLimits({}), "");
    eq(m.formatScheduleMetadata({ delivery: [{ kind: "email" }], maxRuntimeSeconds: 60 }), "agent - delivery email - timeout 60s");
    eq(m.formatTeamPresets({ maxWorkers: 3, budgetUsd: 0 }), "max workers 3 - budget $0");
    const stale = m.artifactTrustState({
      contentHash: "h2",
      approvals: [],
      shippable: false,
      verdict: { boundHash: "h1", passed: true },
    });
    eq([stale.label, stale.tone], ["Stale verdict", "warn"]);
    const pending = m.artifactTrustState({ contentHash: "h2", approvals: [{ boundHash: "h2" }], shippable: false });
    eq(pending.title, "1 current-hash approval recorded without a verdict.");
  }

  return { rules, cases };
}
