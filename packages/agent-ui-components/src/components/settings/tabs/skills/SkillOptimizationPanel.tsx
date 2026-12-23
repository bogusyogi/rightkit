import { canReviewSkillDraft } from "@rightkit/agent-ui-settings/components/settings/tabs/skills/skillViews";
import { Checkbox } from "@rightkit/react-shell/react";
import Icon from "@rightkit/agent-ui-core/components/Icon";
import { SkillProvenanceReviewPanel } from "./SkillProvenanceReviewPanel.js";
import type { SkillInstallFormPanelProps } from "./types.js";
import { skillsTabClasses, type SkillsTabLook } from "./skillsTabLook.js";

export function SkillInstallFormPanel({
  draft,
  pendingId,
  draftProvenanceReview,
  onDraft,
  onInstall,
  onReviewDraftProvenance,
  look,
}: SkillInstallFormPanelProps) {
  const classes = skillsTabClasses(look);
  return (
    <div className={classes.installCard}>
      <div className="grid grid-cols-[minmax(120px,0.7fr)_minmax(140px,1fr)_minmax(180px,1.2fr)_minmax(120px,0.8fr)] gap-3">
        <label className="flex flex-col gap-1 text-[13px] text-text-2">
          Slug
          <input
            className={classes.installField}
            value={draft.slug}
            onChange={(e) => onDraft({ ...draft, slug: e.target.value })}
            placeholder="security-check"
          />
        </label>
        <label className="flex flex-col gap-1 text-[13px] text-text-2">
          Name
          <input
            className={classes.installField}
            value={draft.name}
            onChange={(e) => onDraft({ ...draft, name: e.target.value })}
            placeholder="Security check"
          />
        </label>
        <label className="flex flex-col gap-1 text-[13px] text-text-2">
          Description
          <input
            className={classes.installField}
            value={draft.description}
            onChange={(e) => onDraft({ ...draft, description: e.target.value })}
            placeholder="Review risky code changes."
          />
        </label>
        <label className="flex flex-col gap-1 text-[13px] text-text-2">
          Tags
          <input
            className={classes.installField}
            value={draft.tags}
            onChange={(e) => onDraft({ ...draft, tags: e.target.value })}
            placeholder="review,security"
          />
        </label>
      </div>
      <div className="grid grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)_auto_auto] gap-3 items-end">
        <label className="flex flex-col gap-1 text-[13px] text-text-2">
          Trigger
          <input
            className={classes.installField}
            value={draft.trigger}
            onChange={(e) => onDraft({ ...draft, trigger: e.target.value })}
            placeholder='event == "SessionStart"'
          />
        </label>
        <label className="flex flex-col gap-1 text-[13px] text-text-2">
          Source URL
          <input
            className={classes.installField}
            value={draft.sourceUrl}
            onChange={(e) => onDraft({ ...draft, sourceUrl: e.target.value })}
            placeholder="https://github.com/org/repo/tree/main/skills/name"
          />
        </label>
        <Checkbox checked={draft.enabled} onChange={(checked) => onDraft({ ...draft, enabled: checked })} label="Enabled" className="inline-flex items-center gap-2 h-9 text-[13px] text-text-2" />
        <button
          type="button"
          className={classes.installReview}
          disabled={!canReviewSkillDraft(draft, pendingId)}
          onClick={onReviewDraftProvenance}
        >
          <Icon name="search" /> {pendingId === "install:provenance" ? "Reviewing" : "Review"}
        </button>
        <button
          type="button"
          className={classes.installSubmit}
          disabled={pendingId === "install"}
          onClick={onInstall}
        >
          <Icon name="plus" /> Install
        </button>
      </div>
      {draftProvenanceReview ? <SkillProvenanceReviewPanel rowClassName={classes.provenanceRow} metaClassName={classes.proposalMeta} review={draftProvenanceReview} /> : null}
      <label className="flex flex-col gap-1 text-[13px] text-text-2">
        Body
        <textarea
          className={classes.installBody}
          value={draft.content}
          onChange={(e) => onDraft({ ...draft, content: e.target.value })}
          placeholder="# Skill body"
        />
      </label>
    </div>
  );
}
