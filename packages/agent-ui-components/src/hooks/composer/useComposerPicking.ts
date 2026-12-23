import { useMemo } from "react";
import { useListNavigation, type ListNavigation } from "@rightkit/platform-ui/headless";
import type { CommandInfo, WorkspaceMention } from "@rightkit/agent-ui-core/lib/daemon";
import type { SkillItem } from "@rightkit/agent-ui-core/lib/types";
import type { ComposerCompletion } from "@rightkit/agent-ui-core/lib/composer/completionRanking";
import { createSkillReference } from "@rightkit/agent-ui-core/lib/types/references";
import { useReferenceStore } from "@rightkit/agent-ui-core/state/referenceStore";
import type { PopoverItem } from "../../components/app/composerIsland/MentionPopover.js";
import { useComposerCompletions } from "../useComposerCompletions.js";

/** Slash, mention and skill completion over the composer text: the items and what picking one does. */
export function useComposerPicking({
  composer,
  changeComposer,
  commands,
  skills,
  workspaceRoot,
  historyActive,
  showGoalComposer,
  onToggleGoalComposer,
  focusEditor,
}: {
  composer: string;
  changeComposer: (value: string) => void;
  commands: CommandInfo[];
  skills: SkillItem[];
  workspaceRoot: string;
  historyActive: boolean;
  showGoalComposer: boolean;
  onToggleGoalComposer: () => void;
  focusEditor: () => void;
}) {
  const completion = useComposerCompletions({
    value: composer,
    commands,
    skills,
    workspaceRoot,
    historyActive,
  });
  const mentionTrigger = completion.trigger;
  const mentionItems = useMemo<PopoverItem[]>(
    () =>
      completion.items.flatMap((item): PopoverItem[] => {
        if (item.kind === "command" && item.command)
          return [{ kind: "command", key: item.key, command: item.command }];
        if (item.kind === "mention" && item.mention)
          return [{ kind: "mention", key: item.key, mention: item.mention }];
        if (item.kind === "skill" && item.skill)
          return [{ kind: "skill", key: item.key, skill: item.skill }];
        return [];
      }),
    [completion.items],
  );

  const spaced = (text: string) => (text && !/\s$/.test(text) ? `${text} ` : text);

  function pickMention(mention: WorkspaceMention) {
    if (!mentionTrigger) return;
    changeComposer(`${spaced(composer.slice(0, mentionTrigger.start))}${mention.insertText} `);
  }

  function pickCommand(command: CommandInfo) {
    if (command.name.toLowerCase() === "goal") {
      changeComposer("");
      if (!showGoalComposer) onToggleGoalComposer();
      window.setTimeout(focusEditor, 0);
      return;
    }
    changeComposer(`/${command.name} `);
  }

  function pickSkill(skill: SkillItem) {
    const reference = createSkillReference(skill);
    if (reference) useReferenceStore.getState().addReferences([reference]);
    if (completion.state.mode === "slash-command") {
      changeComposer(`/${skill.slug} `);
      return;
    }
    const before =
      mentionTrigger?.kind === "skill" ? composer.slice(0, mentionTrigger.start) : composer;
    changeComposer(`${spaced(before)}@${skill.slug} `);
  }

  function pickCompletion(item: ComposerCompletion) {
    if (item.kind === "command" && item.command) pickCommand(item.command);
    else if (item.kind === "skill" && item.skill) pickSkill(item.skill);
    else if (item.kind === "mention" && item.mention) pickMention(item.mention);
    completion.close();
  }

  const nav: ListNavigation = useListNavigation({
    count: completion.items.length,
    focusOwner: "input",
    scrollIntoView: true,
    resetKey: `${completion.state.mode}:${completion.state.anchor.start}:${completion.state.query}`,
    onActivate: (index) => {
      const item = completion.items[index];
      if (item) pickCompletion(item);
    },
  });

  return { completion, mentionItems, nav, pickCommand, pickMention, pickSkill, pickCompletion };
}
