import { useEffect, useState } from "react";
import { useDeliveryStore } from "@rightkit/agent-ui-core/state/deliveryStore";
import type { DaemonConfig, DeliveryHostKind } from "@rightkit/agent-ui-core/lib/types";

/** A workspace whose trust the engine does not report is not trusted. */
export function deliveryTrustLabel(snapshot: { authority: { trustLabel?: string | null } } | null | undefined): string {
  return snapshot?.authority.trustLabel ?? "untrusted";
}

/** Delivery pane behaviour: snapshot loading, form fields, capability gates and every git and pull-request action. */
export function useDeliveryPanel(
  config: DaemonConfig | null,
  workspaceRoot: string,
  initialHost: DeliveryHostKind = "local",
) {
  const store = useDeliveryStore();
  const { snapshot, actionPending, loadSnapshot } = store;

  const [host, setHost] = useState<DeliveryHostKind>(initialHost);
  const [branchInput, setBranchInput] = useState("");
  const [baseInput, setBaseInput] = useState("");
  const [stageInput, setStageInput] = useState("");
  const [commitMessage, setCommitMessage] = useState("");
  const [prTitle, setPrTitle] = useState("");
  const [prBody, setPrBody] = useState("");
  const [prId, setPrId] = useState("");
  const [checkId, setCheckId] = useState("");
  const [confirmAction, setConfirmAction] = useState<"push" | "pr-create" | null>(null);

  useEffect(() => {
    if (config && workspaceRoot.trim()) {
      void loadSnapshot(config, workspaceRoot, host);
    }
  }, [config, workspaceRoot, host, loadSnapshot]);

  const capabilities = snapshot?.capabilities ?? [];
  const hostUnavailable =
    snapshot && !snapshot.hostAvailable ? (snapshot.hostUnavailableReason ?? "Host unavailable") : null;

  const gitCapability = capabilities.find((c) => c.kind === "git");
  const prCapability = capabilities.find((c) => c.kind === "pullRequest");
  const checksCapability = capabilities.find((c) => c.kind === "checks");
  const logsCapability = capabilities.find((c) => c.kind === "failingLogs");
  const commandCapability = capabilities.find((c) => c.kind === "backgroundCommand");

  const stagePaths = () => stageInput.trim().split(/\s+/).filter(Boolean);
  const noGit = !config || !gitCapability?.available;
  const noCheck = !config || !prId.trim() || !checkId.trim();
  const noPr = !config || !prId.trim();

  const disabled = {
    pull: noGit || actionPending === "pull",
    push: noGit || actionPending === "push",
    commit: noGit || !commitMessage.trim() || actionPending === "commit",
    branches: noGit || actionPending === "branches",
    worktrees: noGit || actionPending === "worktrees",
    createWorktree: !config || !branchInput.trim() || actionPending === "create-worktree",
    stage: !config || !stageInput.trim() || actionPending === "stage",
    unstage: !config || !stageInput.trim() || actionPending === "unstage",
    createPr: !config || !prCapability?.available || actionPending === "pr-create",
    viewPr: noPr || actionPending === "pr-view",
    checks: noPr || actionPending === "pr-checks",
    threads: noPr || actionPending === "pr-threads",
    checkLogs: noCheck || !logsCapability?.available || actionPending === "pr-check-logs",
    rerunCheck: noCheck || !checksCapability?.available || actionPending === "pr-rerun",
  };

  const actions = {
    pull: () => config && void store.pullBranch(config, workspaceRoot),
    commit: () =>
      config && void store.commitChanges(config, { workspaceRoot, message: commitMessage.trim() }),
    loadBranches: () => config && void store.loadBranches(config, workspaceRoot),
    loadWorktrees: () => config && void store.loadWorktrees(config, workspaceRoot),
    createWorktree: () =>
      config &&
      void store.createWorktree(config, {
        workspaceRoot,
        branch: branchInput.trim(),
        base: baseInput.trim() || undefined,
      }),
    stage: () => config && void store.stagePaths(config, workspaceRoot, stagePaths()),
    unstage: () => config && void store.unstagePaths(config, workspaceRoot, stagePaths()),
    viewPr: () => config && void store.loadPullRequest(config, workspaceRoot, prId.trim()),
    listChecks: () => config && void store.listPullRequestChecks(config, workspaceRoot, prId.trim()),
    listThreads: () => config && void store.listPullRequestThreads(config, workspaceRoot, prId.trim()),
    checkLogs: () =>
      config && void store.loadCheckLogs(config, workspaceRoot, prId.trim(), checkId.trim()),
    rerunCheck: () => config && void store.rerunCheck(config, workspaceRoot, prId.trim(), checkId.trim()),
    confirmPush: () => {
      if (!config) return;
      void store.pushBranch(config, { workspaceRoot }).then(() => setConfirmAction(null));
    },
    confirmPr: () => {
      if (!config) return;
      void store
        .createPullRequest(config, {
          workspaceRoot,
          title: prTitle.trim() || undefined,
          body: prBody.trim() || undefined,
        })
        .then(() => setConfirmAction(null));
    },
  };

  return {
    trustLabel: deliveryTrustLabel(snapshot),
    snapshot,
    snapshotPending: store.snapshotPending,
    history: store.history,
    actionPending,
    error: store.error,
    clearHistory: store.clearHistory,
    host,
    setHost,
    branchInput,
    setBranchInput,
    baseInput,
    setBaseInput,
    stageInput,
    setStageInput,
    commitMessage,
    setCommitMessage,
    prTitle,
    setPrTitle,
    prBody,
    setPrBody,
    prId,
    setPrId,
    checkId,
    setCheckId,
    confirmAction,
    setConfirmAction,
    capabilities,
    hostUnavailable,
    gitCapability,
    commandCapability,
    disabled,
    actions,
  };
}

/** A command succeeded only when it exited on its own with zero. */
export function deliveryCommandSucceeded(row: { status: string; exitCode?: number | null }): boolean {
  return row.status === "exited" && row.exitCode === 0;
}
