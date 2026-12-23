import { Select } from "@rightkit/react-shell/react";
import type { ComponentProps, ComponentType } from "react";
import ComparePanel from "./ComparePanel.js";
import {
  AuditPanel,
  BenchmarksPanel,
  FinetuningPanel,
  LearningPanel,
  MetricsPanel,
  ProposalsPanel,
  RolloutsPanel,
  TastePanel,
} from "./RuntimePanels.js";
import TeamsRuntimePanel from "./runtime/TeamsRuntimePanel.js";
import SchedulesRuntimePanel from "./runtime/SchedulesRuntimePanel.js";
import WebhookTriggersRuntimePanel from "./runtime/WebhookTriggersRuntimePanel.js";
import ObservabilityRuntimePanel from "./runtime/ObservabilityRuntimePanel.js";
import HarnessRadarPanel from "./runtime/HarnessRadarPanel.js";
import SpecsRuntimePanel from "./runtime/SpecsRuntimePanel.js";
import RecipesRuntimePanel from "./runtime/RecipesRuntimePanel.js";
import MessagesRuntimePanel from "./runtime/MessagesRuntimePanel.js";
import MemoryRuntimePanel from "./runtime/MemoryRuntimePanel.js";
import ContextRuntimePanel from "./runtime/ContextRuntimePanel.js";
import ReviewRoomPanel from "./runtime/ReviewRoomPanel.js";
import ArtifactRowsPanel from "./runtime/ArtifactRowsPanel.js";
import { AutomationsPanel, WorkflowInboxPanel } from "./runtime/WorkflowControlPanels.js";
import { runtimeLabel } from "./runtime/runtimeTabs.js";
import { RUNTIME_PICKER_TABS, RUNTIME_TABS } from "./runtime/runtimePaneTabs.js";
import { useLabViewPicker } from "./runtime/useLabViewPicker.js";
import type { SpecsLook } from "./runtime/specs/specsLook.js";
import type { PanelLook } from "./runtime/panels/shared.js";
import { renderRows, type RuntimeRowsLook } from "./runtime/runtimeTabsRenderRows.js";
import type { RuntimePaneProps, RuntimeTab } from "./runtime/runtimePaneTypes.js";

const LAB_VIEWS_TOGGLE = "lab-views";

export type RuntimePaneComponents = {
  ComparePanel: ComponentType<ComponentProps<typeof ComparePanel>>;
  AuditPanel: ComponentType<ComponentProps<typeof AuditPanel>>;
  BenchmarksPanel: ComponentType<ComponentProps<typeof BenchmarksPanel>>;
  FinetuningPanel: ComponentType<ComponentProps<typeof FinetuningPanel>>;
  LearningPanel: ComponentType<ComponentProps<typeof LearningPanel>>;
  ProposalsPanel: ComponentType<ComponentProps<typeof ProposalsPanel>>;
  RolloutsPanel: ComponentType<ComponentProps<typeof RolloutsPanel>>;
  TeamsRuntimePanel: ComponentType<ComponentProps<typeof TeamsRuntimePanel>>;
  SchedulesRuntimePanel: ComponentType<ComponentProps<typeof SchedulesRuntimePanel>>;
  WebhookTriggersRuntimePanel: ComponentType<ComponentProps<typeof WebhookTriggersRuntimePanel>>;
  ObservabilityRuntimePanel: ComponentType<ComponentProps<typeof ObservabilityRuntimePanel>>;
  HarnessRadarPanel: ComponentType<ComponentProps<typeof HarnessRadarPanel>>;
  RecipesRuntimePanel: ComponentType<ComponentProps<typeof RecipesRuntimePanel>>;
  MemoryRuntimePanel: ComponentType<ComponentProps<typeof MemoryRuntimePanel>>;
  ContextRuntimePanel: ComponentType<ComponentProps<typeof ContextRuntimePanel>>;
  ReviewRoomPanel: ComponentType<ComponentProps<typeof ReviewRoomPanel>>;
  ArtifactRowsPanel: ComponentType<ComponentProps<typeof ArtifactRowsPanel>>;
};

export type RuntimePaneLook = {
  header: string;
  title: string;
  picker: string;
  rows?: RuntimeRowsLook;
  messages?: ComponentProps<typeof MessagesRuntimePanel>["classNames"];
  specs?: Partial<SpecsLook>;
  panels?: Partial<PanelLook>;
};

const presentRuntimePaneLook: RuntimePaneLook = {
  header: "flex items-center gap-4 px-6 py-4 border-b border-line flex-shrink-0",
  title: "text-[16px] font-bold text-text",
  picker: "h-8 rounded-lg border border-line bg-panel px-2.5 text-[12px] text-text-2 outline-none cursor-pointer hover:border-line-2 hover:text-text",
};

export default function RuntimePane<Tab extends RuntimeTab = RuntimeTab>({
  artifacts,
  learning,
  benchmarks,
  taskGraph,
  taste,
  roleMetrics,
  rollouts,
  finetuning,
  proposals,
  audit,
  runtimeMiddlewareSnapshot,
  runtimeSpans,
  runtimeObservations,
  harnessRadar,
  harnessRadarSchedulePending,
  specs,
  selectedSpecId,
  activeSessionSpecId,
  sessionSpecCompletion,
  specClarifyResult,
  specPlanResult,
  specChecklistResult,
  specImplementResult,
  specEnvelope,
  specAnalysis,
  specTrace,
  specConstitutionDecisions,
  specActionPending,
  specDraft,
  specTaskDraft,
  specConstitutionDraft,
  recipes,
  selectedRecipeId,
  recipeJsonDraft,
  recipeUrlDraft,
  recipeParamsDraft,
  recipeValidation,
  renderedRecipe,
  recipeRuns,
  recipeActionPending,
  recipeScheduleOpen,
  recipeScheduleDraft,
  runtimeMessages,
  messageStorePath,
  memoryEntries,
  memoryQuery,
  memoryDraft,
  memoryKeywordDraft,
  memoryActionPending,
  teams,
  teamStorePath,
  teamActionPending,
  teamRunPendingName,
  schedules,
  scheduleStorePath,
  scheduleRunStorePath,
  scheduleAdminAuditStorePath,
  scheduleAdminAudit,
  scheduleActionPending,
  scheduleDraft,
  webhookTriggers,
  webhookTriggerAudit,
  webhookTriggerPending,
  webhookTriggerLoading,
  webhookTriggerError,
  webhookTriggerDraft,
  runtimeTab,
  onRuntimeTab,
  learningActionPending,
  onLearningDecision,
  harnessRadarPromotionPending,
  onPromoteHarnessRadarProposal,
  onScheduleHarnessRadarRefresh,
  onDeleteTeam,
  onRunTeam,
  onMemoryQuery,
  onMemoryDraft,
  onMemoryKeywordDraft,
  onAddMemory,
  onDeleteSchedule,
  onScheduleDraft,
  onEditSchedule,
  onResetScheduleDraft,
  onSaveSchedule,
  onScheduleTimeZone,
  onRunSchedule,
  onSchedulePaused,
  onRefreshWebhookTriggers,
  onWebhookTriggerDraft,
  onEditWebhookTrigger,
  onResetWebhookTriggerDraft,
  onSaveWebhookTrigger,
  onWebhookTriggerEnabled,
  onDeleteWebhookTrigger,
  onSelectSpec,
  onSpecDraft,
  onSpecTaskDraft,
  onSpecConstitutionDraft,
  onCreateSpec,
  onAddSpecTask,
  onAnalyzeSpec,
  onClarifySpec,
  onPlanSpec,
  onChecklistSpec,
  onImplementSpec,
  onRecordSpecConstitutionDecision,
  onBindSessionSpec,
  onClearSessionSpec,
  onSelectRecipe,
  onRecipeJsonDraft,
  onRecipeUrlDraft,
  onRecipeParamsDraft,
  onValidateRecipeDraft,
  onInstallRecipeDraft,
  onInstallRecipeFile,
  onInstallRecipeUrl,
  onOpenRecipeRunTarget,
  onRenderSelectedRecipe,
  onRunSelectedRecipe,
  onOpenRecipeSchedule,
  onRecipeScheduleOpen,
  onRecipeScheduleDraft,
  onScheduleSelectedRecipe,
  config,
  compareModels,
  selected,
  benchmarkActionPending,
  terminalBenchTasks,
  terminalBenchActionPending,
  latestTerminalBenchResult,
  onRunBenchmark,
  onRunTerminalBench,
  components,
  look,
}: RuntimePaneProps<Tab> & {
  components?: Partial<RuntimePaneComponents>;
  look?: Partial<RuntimePaneLook>;
}) {
  const Panel: RuntimePaneComponents = {
    ComparePanel,
    AuditPanel,
    BenchmarksPanel,
    FinetuningPanel,
    LearningPanel,
    ProposalsPanel,
    RolloutsPanel,
    TeamsRuntimePanel,
    SchedulesRuntimePanel,
    WebhookTriggersRuntimePanel,
    ObservabilityRuntimePanel,
    HarnessRadarPanel,
    RecipesRuntimePanel,
    MemoryRuntimePanel,
    ContextRuntimePanel,
    ReviewRoomPanel,
    ArtifactRowsPanel,
    ...components,
  };
  const l = { ...presentRuntimePaneLook, ...look };
  const { showLabViews, pickerTabs, toggleLabViews } = useLabViewPicker(
    RUNTIME_TABS,
    RUNTIME_PICKER_TABS,
    runtimeTab,
  );
  const pickerOptions: { value: RuntimeTab | typeof LAB_VIEWS_TOGGLE; label: string }[] = [
    ...pickerTabs.map((tab) => ({ value: tab, label: runtimeLabel(tab) })),
    { value: LAB_VIEWS_TOGGLE, label: showLabViews ? "Hide lab views" : "Show lab views" },
  ];
  return (
    <section className="flex flex-col flex-1 min-h-0 overflow-hidden">
      <div className={l.header}>
        <h2 className={l.title}>Runtime</h2>
        <label className="ml-auto inline-flex items-center gap-2 text-[12px] text-text-3">
          <span className="sr-only">Runtime view</span>
          <Select value={runtimeTab} options={pickerOptions} onChange={(value) => {
            if (value === LAB_VIEWS_TOGGLE) toggleLabViews();
            else onRuntimeTab(value as Tab);
          }} label="Runtime view" className={l.picker} />
        </label>
      </div>
      {runtimeTab === "context" && <Panel.ContextRuntimePanel config={config} />}
      {runtimeTab === "taste" && <TastePanel look={l.panels} rows={taste} />}
      {runtimeTab === "metrics" && <MetricsPanel look={l.panels} rows={roleMetrics} />}
      {runtimeTab === "rollouts" && <Panel.RolloutsPanel rows={rollouts} />}
      {runtimeTab === "finetuning" && <Panel.FinetuningPanel rows={finetuning} />}
      {runtimeTab === "proposals" && <Panel.ProposalsPanel rows={proposals} />}
      {runtimeTab === "learning" && (
        <Panel.LearningPanel
          rows={learning}
          pendingId={learningActionPending}
          onDecision={onLearningDecision}
        />
      )}
      {runtimeTab === "compare" && <Panel.ComparePanel config={config} models={compareModels} />}
      {runtimeTab === "audit" && <Panel.AuditPanel view={audit} />}
      {runtimeTab === "room" && <Panel.ReviewRoomPanel />}
      {runtimeTab === "memory" && (
        <Panel.MemoryRuntimePanel
          entries={memoryEntries}
          query={memoryQuery}
          draft={memoryDraft}
          keywordDraft={memoryKeywordDraft}
          pending={memoryActionPending}
          onQuery={onMemoryQuery}
          onDraft={onMemoryDraft}
          onKeywordDraft={onMemoryKeywordDraft}
          onAdd={onAddMemory}
        />
      )}
      {runtimeTab === "messages" && (
        <MessagesRuntimePanel classNames={l.messages} messages={runtimeMessages} messageStorePath={messageStorePath} />
      )}
      {runtimeTab === "observability" && (
        <Panel.ObservabilityRuntimePanel
          middleware={runtimeMiddlewareSnapshot}
          spans={runtimeSpans}
          observations={runtimeObservations}
        />
      )}
      {runtimeTab === "harness" && (
        <Panel.HarnessRadarPanel
          snapshot={harnessRadar}
          pendingPromotionId={harnessRadarPromotionPending}
          schedulePending={harnessRadarSchedulePending}
          onPromoteProposal={onPromoteHarnessRadarProposal}
          onScheduleRefresh={onScheduleHarnessRadarRefresh}
        />
      )}
      {runtimeTab === "specs" && (
        <SpecsRuntimePanel
          look={l.specs}
          specs={specs}
          selectedSpecId={selectedSpecId}
          activeSessionSpecId={activeSessionSpecId}
          sessionSpecCompletion={sessionSpecCompletion}
          clarifyResult={specClarifyResult}
          planResult={specPlanResult}
          checklistResult={specChecklistResult}
          implementResult={specImplementResult}
          envelope={specEnvelope}
          analysis={specAnalysis}
          trace={specTrace}
          constitutionDecisions={specConstitutionDecisions}
          pending={specActionPending}
          draft={specDraft}
          taskDraft={specTaskDraft}
          constitutionDraft={specConstitutionDraft}
          onSelect={onSelectSpec}
          onDraft={onSpecDraft}
          onTaskDraft={onSpecTaskDraft}
          onConstitutionDraft={onSpecConstitutionDraft}
          onCreate={onCreateSpec}
          onAddTask={onAddSpecTask}
          onAnalyze={onAnalyzeSpec}
          onClarify={onClarifySpec}
          onPlan={onPlanSpec}
          onChecklist={onChecklistSpec}
          onImplement={onImplementSpec}
          onRecordConstitutionDecision={onRecordSpecConstitutionDecision}
          onBindSessionSpec={onBindSessionSpec}
          onClearSessionSpec={onClearSessionSpec}
        />
      )}
      {runtimeTab === "recipes" && (
        <Panel.RecipesRuntimePanel
          recipes={recipes}
          selectedRecipeId={selectedRecipeId}
          recipeJsonDraft={recipeJsonDraft}
          recipeUrlDraft={recipeUrlDraft}
          recipeParamsDraft={recipeParamsDraft}
          recipeValidation={recipeValidation}
          renderedRecipe={renderedRecipe}
          recipeRuns={recipeRuns}
          pendingId={recipeActionPending}
          scheduleOpen={recipeScheduleOpen}
          scheduleDraft={recipeScheduleDraft}
          onSelectRecipe={onSelectRecipe}
          onRecipeJsonDraft={onRecipeJsonDraft}
          onRecipeUrlDraft={onRecipeUrlDraft}
          onRecipeParamsDraft={onRecipeParamsDraft}
          onValidateDraft={onValidateRecipeDraft}
          onInstallDraft={onInstallRecipeDraft}
          onInstallFile={onInstallRecipeFile}
          onInstallUrl={onInstallRecipeUrl}
          onOpenRunTarget={onOpenRecipeRunTarget}
          onRenderSelected={onRenderSelectedRecipe}
          onRunSelected={onRunSelectedRecipe}
          onOpenSchedule={onOpenRecipeSchedule}
          onScheduleOpen={onRecipeScheduleOpen}
          onScheduleDraft={onRecipeScheduleDraft}
          onScheduleSelected={onScheduleSelectedRecipe}
        />
      )}
      {runtimeTab === "teams" && (
        <Panel.TeamsRuntimePanel
          teams={teams}
          teamStorePath={teamStorePath}
          pendingName={teamActionPending}
          runPendingName={teamRunPendingName}
          selectedSessionId={selected?.id}
          onDelete={onDeleteTeam}
          onRun={onRunTeam}
        />
      )}
      {runtimeTab === "schedules" && (
        <Panel.SchedulesRuntimePanel
          schedules={schedules}
          scheduleStorePath={scheduleStorePath}
          scheduleRunStorePath={scheduleRunStorePath}
          scheduleAdminAuditStorePath={scheduleAdminAuditStorePath}
          scheduleAdminAudit={scheduleAdminAudit}
          pendingId={scheduleActionPending}
          draft={scheduleDraft}
          onDelete={onDeleteSchedule}
          onDraft={onScheduleDraft}
          onEdit={onEditSchedule}
          onResetDraft={onResetScheduleDraft}
          onSave={onSaveSchedule}
          onTimeZone={onScheduleTimeZone}
          onRun={onRunSchedule}
          onPaused={onSchedulePaused}
        />
      )}
      {runtimeTab === "triggers" && (
        <Panel.WebhookTriggersRuntimePanel
          connected={Boolean(config)}
          daemonUrl={config?.url || ""}
          triggers={webhookTriggers}
          audit={webhookTriggerAudit}
          loading={webhookTriggerLoading}
          error={webhookTriggerError}
          pendingId={webhookTriggerPending}
          draft={webhookTriggerDraft}
          onRefresh={onRefreshWebhookTriggers}
          onDraft={onWebhookTriggerDraft}
          onEdit={onEditWebhookTrigger}
          onResetDraft={onResetWebhookTriggerDraft}
          onSave={onSaveWebhookTrigger}
          onEnabled={onWebhookTriggerEnabled}
          onDelete={onDeleteWebhookTrigger}
        />
      )}
      {runtimeTab === "automations" && <AutomationsPanel config={config} />}
      {runtimeTab === "inbox" && <WorkflowInboxPanel config={config} onRuntimeTab={onRuntimeTab as (tab: RuntimeTab) => void} />}
      {(runtimeTab === "artifacts" || runtimeTab === "taskgraph") && (
        <div className="flex-1 min-h-0 overflow-y-auto flex flex-col divide-y divide-line">
          {runtimeTab === "artifacts" && <Panel.ArtifactRowsPanel artifacts={artifacts} />}
          {runtimeTab === "taskgraph" &&
            renderRows(taskGraph, (t) => [t.title, t.doneWhen, String(t.state)], l.rows)}
        </div>
      )}
      {runtimeTab === "benchmarks" && (
        <Panel.BenchmarksPanel
          rows={benchmarks}
          selectedSessionId={selected?.id}
          pending={benchmarkActionPending}
          terminalBenchTasks={terminalBenchTasks}
          terminalBenchPending={terminalBenchActionPending}
          latestTerminalBenchResult={latestTerminalBenchResult}
          onRunBenchmark={onRunBenchmark}
          onRunTerminalBench={onRunTerminalBench}
        />
      )}
    </section>
  );
}

export type { RuntimeTab } from "./runtime/runtimePaneTypes.js";
