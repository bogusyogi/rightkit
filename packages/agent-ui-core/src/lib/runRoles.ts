import type {
  ArtifactRow,
  GoalSnapshotV1,
  ProtocolEvent,
  TaskNode,
  VerificationIssue,
} from "./types.js";

export type RunStepState = "ok" | "warn" | "fail" | "run";
export type RunStage = "plan" | "work" | "signoff" | "review";

export interface RunAgent {
  id: string;
  role: string;
  title: string;
  state: RunStepState;
  startedAt: string;
  endedAt: string | null;
  summary: string | null;
  tools: string[];
}

export interface RunStep {
  key: string;
  role: string;
  stage: RunStage;
  state: RunStepState;
  agents: RunAgent[];
  tasks: TaskNode[];
}

export interface RunCheck {
  passed: boolean;
  summary: string;
  issues: VerificationIssue[];
}

export interface RoleRun {
  key: string;
  prompt: string | null;
  laterSamePrompts: number;
  latest: boolean;
  startedAt: string;
  endedAt: string;
  steps: RunStep[];
  check: RunCheck | null;
  planJury: string | null;
}

export interface RunVerdict {
  kind: "refused" | "fixing" | "passed";
  title: string;
  detail: string;
  issues: VerificationIssue[];
}

export interface RunWording {
  roleLabel: (role: string) => string;
  cancelledBy: (actor: string) => string;
  plannerPhase: string;
  planCheckPhase: string;
  signoffPhase: string;
  reviewPhase: string;
  workPhase: string;
  fixingTitle: string;
  refusedTitle: string;
  goalUnfinished: (status: string | null) => string;
  goalUnverified: string;
  passedTitle: string;
}

export function defaultRoleLabel(role: string): string {
  return role ? role.charAt(0).toUpperCase() + role.slice(1).replace(/[-_]/g, " ") : role;
}

export const DEFAULT_RUN_WORDING: RunWording = {
  roleLabel: defaultRoleLabel,
  cancelledBy: (actor) => `Cancelled by ${actor}.`,
  plannerPhase: "Planner",
  planCheckPhase: "Plan check",
  signoffPhase: "Signoff",
  reviewPhase: "Review",
  workPhase: "Coder",
  fixingTitle: "Fixing failed checks",
  refusedTitle: "Incomplete",
  goalUnfinished: (status) => `Goal status: ${status ?? "unverified"}.`,
  goalUnverified: "Checks passed; the goal is unverified.",
  passedTitle: "Passed",
};

const JURY_ROLES = new Set(["challenger", "auditor", "architect"]);
const FIXER_ROLES = new Set(["coder", "debugger"]);

function replyState(role: string, success: boolean, summary: string): RunStepState {
  if (!success) return "fail";
  if (role !== "signoff" && !JURY_ROLES.has(role)) return "ok";
  const verdict = /VERDICT:\s*(PASS|APPROVE|FAIL|REJECT)/i.exec(summary)?.[1]?.toUpperCase();
  if (verdict === "PASS" || verdict === "APPROVE") return "ok";
  if (verdict === "FAIL" || verdict === "REJECT") return "fail";
  return "warn";
}

function collectAgents(events: ProtocolEvent[], wording: RunWording): RunAgent[] {
  const agents = new Map<string, RunAgent>();
  for (const event of events) {
    if (event.$kind === "subAgentSpawned") {
      if (agents.has(event.subSessionId)) continue;
      agents.set(event.subSessionId, {
        id: event.subSessionId,
        role: event.role,
        title: event.taskTitle,
        state: "run",
        startedAt: event.createdAt,
        endedAt: null,
        summary: null,
        tools: [],
      });
    } else if (event.$kind === "subAgentOutput") {
      const agent = agents.get(event.subSessionId);
      if (agent && event.outputKind === "toolCall" && event.toolName) {
        agent.tools.push(event.toolName);
      }
    } else if (event.$kind === "subAgentCompleted") {
      const agent = agents.get(event.subSessionId);
      if (!agent || agent.endedAt) continue;
      agent.endedAt = event.createdAt;
      agent.summary = event.summary;
      agent.state = replyState(agent.role, event.success, event.summary);
    } else if (event.$kind === "subAgentCancelled") {
      const agent = agents.get(event.subSessionId);
      if (!agent || agent.endedAt) continue;
      agent.endedAt = event.createdAt;
      agent.state = "warn";
      agent.summary = wording.cancelledBy(event.cancelledBy);
    }
  }
  return [...agents.values()];
}

function groupState(agents: RunAgent[]): RunStepState {
  for (const state of ["run", "fail", "warn"] as const) {
    if (agents.some((agent) => agent.state === state)) return state;
  }
  return "ok";
}

function buildSteps(agents: RunAgent[], tasks: TaskNode[]): RunStep[] {
  const steps: RunStep[] = [];
  let worked = false;
  for (const agent of agents) {
    let stage: RunStage = "work";
    if (agent.role === "planner") stage = "plan";
    else if (agent.role === "signoff") stage = "signoff";
    else if (JURY_ROLES.has(agent.role)) stage = !worked && tasks.length > 0 ? "plan" : "review";
    if (stage === "work" || stage === "signoff") worked = true;
    const last = steps[steps.length - 1];
    if (last && last.role === agent.role && last.stage === stage) {
      last.agents.push(agent);
      last.state = groupState(last.agents);
      continue;
    }
    steps.push({
      key: agent.id,
      role: agent.role,
      stage,
      state: groupState([agent]),
      agents: [agent],
      tasks: [],
    });
  }
  if (tasks.length > 0) {
    const planner = steps.find((step) => step.role === "planner");
    if (planner) planner.tasks = tasks;
    else
      steps.unshift({
        key: "plan",
        role: "planner",
        stage: "plan",
        state: "ok",
        agents: [],
        tasks,
      });
  }
  return steps;
}

function lastCheck(events: ProtocolEvent[]): (RunCheck & { seq: number }) | null {
  for (let index = events.length - 1; index >= 0; index -= 1) {
    const event = events[index];
    if (event.$kind === "verificationFinished" && event.tool === "signoff") {
      return {
        seq: event.seq,
        passed: event.passed,
        summary: event.summary,
        issues: event.issues,
      };
    }
  }
  return null;
}

function hadRoles(events: ProtocolEvent[]): boolean {
  return events.some(
    (event) =>
      (event.$kind === "dispatchDecided" && event.strategy === "multi-agent") ||
      (event.$kind === "subAgentSpawned" && event.role === "signoff") ||
      (event.$kind === "verificationFinished" && event.tool === "signoff"),
  );
}

function artifactsBetween(
  artifacts: ArtifactRow[],
  kind: string,
  from: string,
  until: string | null,
): ArtifactRow[] {
  const start = Date.parse(from);
  const end = until ? Date.parse(until) : Number.POSITIVE_INFINITY;
  return artifacts.filter((artifact) => {
    const at = Date.parse(artifact.createdAt);
    return artifact.kind === kind && at >= start && at < end;
  });
}

export function deriveRoleRuns(
  events: ProtocolEvent[],
  artifacts: ArtifactRow[],
  wording: RunWording = DEFAULT_RUN_WORDING,
): RoleRun[] {
  const ordered = [...events].sort((a, b) => a.seq - b.seq);
  const turns: ProtocolEvent[][] = [];
  for (const event of ordered) {
    if (event.$kind === "userMessageSubmitted" || turns.length === 0) turns.push([]);
    turns[turns.length - 1].push(event);
  }
  const runs: RoleRun[] = [];
  turns.forEach((turn, index) => {
    if (!hadRoles(turn)) return;
    let tasks: TaskNode[] = [];
    for (const event of turn) {
      if (event.$kind === "taskGraphUpdated") tasks = event.tasks;
    }
    const steps = buildSteps(collectAgents(turn, wording), tasks);
    if (steps.length === 0) return;
    const head = turn[0];
    const prompt = head.$kind === "userMessageSubmitted" ? head.text : null;
    const later = turns.slice(index + 1);
    const nextHead = later[0]?.[0];
    const jury = artifactsBetween(
      artifacts,
      "plan_jury",
      head.createdAt,
      nextHead?.createdAt ?? null,
    ).pop();
    const check = lastCheck(turn);
    const signoff = steps.filter((step) => step.stage === "signoff").pop();
    if (signoff && check && signoff.state !== "run") signoff.state = check.passed ? "ok" : "fail";
    runs.push({
      key: String(head.seq),
      prompt,
      laterSamePrompts: later.filter(
        ([first]) => first.$kind === "userMessageSubmitted" && first.text === prompt,
      ).length,
      latest: later.length === 0,
      startedAt: head.createdAt,
      endedAt: turn[turn.length - 1].createdAt,
      steps,
      check,
      planJury: jury ? jury.meta || (jury.verdict?.summary ?? null) : null,
    });
  });
  return runs;
}

export interface RunPhase {
  key: string;
  label: string;
  state: RunStepState;
  steps: RunStep[];
}

function phaseLabel(steps: RunStep[], wording: RunWording): string {
  const [first] = steps;
  if (first.role === "planner") return wording.plannerPhase;
  if (first.stage === "plan") return wording.planCheckPhase;
  if (first.stage === "signoff") return wording.signoffPhase;
  if (first.stage === "review") return wording.reviewPhase;
  const roles = new Set(steps.map((step) => step.role));
  if (roles.size === 1 || !roles.has("coder")) return wording.roleLabel(first.role);
  return wording.workPhase;
}

function phaseState(steps: RunStep[]): RunStepState {
  const last = steps[steps.length - 1];
  if (last.role === "architect" && last.stage !== "work") return last.state;
  for (const state of ["run", "fail", "warn"] as const) {
    if (steps.some((step) => step.state === state)) return state;
  }
  return "ok";
}

export function runPhases(run: RoleRun, wording: RunWording = DEFAULT_RUN_WORDING): RunPhase[] {
  const groups: RunStep[][] = [];
  for (const step of run.steps) {
    const last = groups[groups.length - 1];
    const joins =
      last && last[0].stage === step.stage && last[0].role !== "planner" && step.role !== "planner";
    if (joins) last.push(step);
    else groups.push([step]);
  }
  return groups.map((steps) => ({
    key: steps[0].key,
    label: phaseLabel(steps, wording),
    state: phaseState(steps),
    steps,
  }));
}

export function deriveVerdict({
  events,
  artifacts,
  run,
  goal,
  isWorking,
  wording = DEFAULT_RUN_WORDING,
}: {
  events: ProtocolEvent[];
  artifacts: ArtifactRow[];
  run: RoleRun | null;
  goal: GoalSnapshotV1 | null;
  isWorking: boolean;
  wording?: RunWording;
}): RunVerdict | null {
  if (isWorking) {
    const failed = lastCheck(events);
    if (!failed || failed.passed) return null;
    const fixing = collectAgents(events.filter((event) => event.seq > failed.seq), wording).some(
      (agent) => FIXER_ROLES.has(agent.role) && agent.state === "run",
    );
    return fixing
      ? {
          kind: "fixing",
          title: wording.fixingTitle,
          detail: failed.summary,
          issues: failed.issues,
        }
      : null;
  }
  if (!run?.latest) return null;
  const review = artifactsBetween(artifacts, "goal_verification", run.startedAt, null).pop();
  const reviewText = review?.verdict?.summary ?? "";
  const check = run.check;
  const stopped = goal?.status === "blocked" || goal?.status === "unmet";
  if (check?.passed === false || (review && !review.shippable) || goal?.verificationState === "failed" || stopped) {
    return {
      kind: "refused",
      title: wording.refusedTitle,
      detail: reviewText || check?.summary || wording.goalUnfinished(goal?.status ?? null),
      issues: check?.issues ?? [],
    };
  }
  if (!check?.passed || !review?.shippable) return null;
  if (goal?.verificationState === "pending") {
    return {
      kind: "refused",
      title: wording.refusedTitle,
      detail: wording.goalUnverified,
      issues: [],
    };
  }
  return { kind: "passed", title: wording.passedTitle, detail: reviewText || check.summary, issues: [] };
}
