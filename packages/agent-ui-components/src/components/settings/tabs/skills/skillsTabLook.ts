import { OfflinePanel } from "@rightkit/agent-ui-settings/components/settings/tabs/shared";

/** Class names the Skills tab and its panels draw with. A host passes only what it changes. */
export interface SkillsTabLook {
  root?: string;
  headerCard?: string;
  headerTitle?: string;
  headerCount?: string;
  viewSwitch?: string;
  viewTab?: string;
  viewTabActive?: string;
  headerRefresh?: string;
  installedCard?: string;
  quietButton?: string;
  strongButton?: string;
  emptyIcon?: string;
  emptyTitle?: string;
  emptyBadge?: string;
  creationCard?: string;
  governanceCard?: string;
  openButton?: string;
  actionButton?: string;
  proposalListCard?: string;
  proposalIdle?: string;
  proposalTag?: string;
  recordChip?: string;
  installCard?: string;
  installField?: string;
  installReview?: string;
  installSubmit?: string;
  installBody?: string;
  runFormCard?: string;
  runFormTitle?: string;
  primaryButton?: string;
  runField?: string;
  runDetailCard?: string;
  runGuidance?: string;
  secondaryButton?: string;
  recordChipAccent?: string;
  runCandidate?: string;
  proposalMeta?: string;
  provenanceRow?: string;
  list?: { frameClassName?: string; idleClassName?: string };
  detail?: { frameClassName?: string; buttonClassName?: string };
  runList?: { frameClassName?: string; idleClassName?: string };
  Offline?: typeof OfflinePanel;
}

const defaults = {
  root: "flex flex-col gap-5 p-6",
  headerCard: "flex flex-wrap items-center gap-3 rounded-xl border border-line bg-panel px-4 py-3",
  headerTitle: "min-w-0 truncate text-[16px] font-bold text-text",
  headerCount: "shrink-0 rounded-full border border-line bg-bg px-2 py-0.5 text-[11px] text-text-3",
  viewSwitch: "inline-flex h-9 shrink-0 rounded-lg border border-line bg-panel p-1",
  viewTab: "inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md px-3 text-[12px]",
  viewTabActive: "bg-panel-2 text-text",
  headerRefresh: "inline-flex h-9 shrink-0 items-center gap-2 whitespace-nowrap rounded-lg border border-line bg-transparent px-4 text-[13px] text-text-2 cursor-pointer hover:bg-panel hover:text-text",
  installedCard: "cr-panel-reveal overflow-hidden rounded-xl border border-line bg-panel",
  quietButton: "border border-line bg-transparent text-text-2 hover:bg-panel-2 hover:text-text",
  strongButton: "border-0 bg-accent text-on-accent hover:opacity-90",
  emptyIcon: "grid h-9 w-9 flex-shrink-0 place-items-center rounded-lg border border-[color-mix(in_srgb,var(--color-accent)_32%,var(--color-line))] bg-[color-mix(in_srgb,var(--color-accent)_8%,transparent)] text-accent",
  emptyTitle: "text-[14px] font-bold text-text",
  emptyBadge: "ml-auto rounded-full border border-line bg-bg px-1.5 py-0.5 text-[10px] uppercase text-text-3",
  creationCard: "flex items-center gap-3 rounded-xl border border-line bg-panel px-4 py-3",
  governanceCard: "flex min-w-0 flex-col overflow-hidden rounded-xl border border-line",
  openButton: "inline-flex h-8 items-center gap-1.5 rounded-lg border border-line bg-transparent px-3 text-[12px] text-text-2 cursor-pointer hover:bg-panel-2 hover:text-text",
  actionButton: "inline-flex h-8 items-center gap-1.5 rounded-lg border border-line bg-transparent px-3 text-[12px] text-text-2 cursor-pointer hover:bg-panel-2 hover:text-text disabled:opacity-40",
  proposalListCard: "flex min-h-0 flex-col overflow-hidden rounded-xl border border-line",
  proposalIdle: "bg-transparent text-text-2 hover:bg-panel hover:text-text",
  proposalTag: "rounded border border-line bg-bg px-1.5 py-0.5 text-[10px] text-accent-2",
  recordChip: "rounded border border-line bg-bg px-2 py-1",
  installCard: "flex flex-col gap-3 border border-line rounded-xl p-4",
  installField: "h-9 px-3 rounded-lg border border-line bg-panel text-text text-[13px] outline-none",
  installReview: "inline-flex items-center gap-2 h-9 px-4 rounded-lg border border-line bg-transparent text-text-2 text-[13px] cursor-pointer hover:bg-panel-2 hover:text-text disabled:opacity-40",
  installSubmit: "inline-flex items-center gap-2 h-9 px-4 rounded-lg border-0 bg-accent text-on-accent font-semibold text-[13px] cursor-pointer hover:opacity-90 disabled:border disabled:border-line disabled:bg-panel-2 disabled:text-text-3",
  installBody: "min-h-[120px] px-3 py-2 rounded-lg border border-line bg-panel text-text text-[13px] leading-5 outline-none font-mono resize-y",
  runFormCard: "rounded-xl border border-line p-4",
  runFormTitle: "text-[13px] font-semibold text-text",
  primaryButton: "inline-flex h-9 items-center gap-2 rounded-lg border-0 bg-accent px-4 text-[13px] font-semibold text-on-accent cursor-pointer hover:opacity-90 disabled:border disabled:border-line disabled:bg-panel-2 disabled:text-text-3",
  runField: "h-9 rounded-lg border border-line bg-panel px-3 text-[13px] text-text outline-none",
  runDetailCard: "flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-line",
  runGuidance: "min-h-[220px] resize-y rounded-lg border border-line bg-panel px-3 py-2 font-mono text-[12px] leading-5 text-text outline-none",
  secondaryButton: "inline-flex h-9 items-center gap-2 rounded-lg border border-line bg-transparent px-4 text-[13px] font-semibold text-text-2 cursor-pointer hover:bg-panel hover:text-text disabled:opacity-40",
  recordChipAccent: "rounded border border-line bg-bg px-2 py-1 text-accent-2",
  runCandidate: "rounded border border-line bg-panel p-2",
  Offline: OfflinePanel,
};

export function skillsTabClasses(look?: SkillsTabLook): SkillsTabLook & typeof defaults {
  return { ...defaults, ...look };
}
