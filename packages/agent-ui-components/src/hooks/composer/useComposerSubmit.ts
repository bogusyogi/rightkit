import { useMemo, useRef, type ClipboardEvent, type KeyboardEvent, type RefObject } from "react";
import type { ComposerCompletion } from "@rightkit/agent-ui-core/lib/composer/completionRanking";
import { planDictationInsertion } from "@rightkit/agent-ui-core/lib/voice/dictation";
import { toast } from "@rightkit/react-shell";
import { useComposerStore } from "@rightkit/agent-ui-core/state/composerStore";
import { useReferenceStore } from "@rightkit/agent-ui-core/state/referenceStore";
import { toDaemonAttachments, useAttachmentStaging } from "@rightkit/agent-ui-hooks/hooks/useAttachmentStaging";
import type { ComposerEditorHandle } from "@rightkit/agent-ui-hooks/hooks/useComposerEditorProjection";
import { addAttachmentFiles, pasteIntoComposer, stagedImageReference } from "../../lib/composer/attachmentFiles.js";

export type ComposerSendAction = "stop" | "queue" | "goal" | "send";

/**
 * What the composer sends and when: staged and picked attachments, the send button's state, the
 * editor's keys and dictated text.
 */
export function useComposerSubmit({
  editorHandleRef,
  workspaceRoot,
  disabled,
  isWorking,
  showGoalComposer,
  completion,
  completionNav,
  onPickCompletion,
  onSubmit,
  onInterrupt,
  onCreateGoal,
}: {
  editorHandleRef: RefObject<ComposerEditorHandle | null>;
  workspaceRoot: string;
  disabled: boolean;
  isWorking: boolean;
  showGoalComposer: boolean;
  completion: { items: ComposerCompletion[]; state: { mode: string }; close: () => void };
  completionNav: { activeIndex: number; move: (event: KeyboardEvent<HTMLTextAreaElement>) => void };
  onPickCompletion: (item: ComposerCompletion) => void;
  onSubmit: () => void;
  onInterrupt: () => void;
  onCreateGoal: (text: string) => void;
}) {
  const composer = useComposerStore((s) => s.composer);
  const changeComposer = useComposerStore((s) => s.changeComposer);
  const navigateHistory = useComposerStore((s) => s.navigateHistory);
  const rememberPrompt = useComposerStore((s) => s.rememberPrompt);
  const attachments = useComposerStore((s) => s.attachments);
  const addAttachments = useComposerStore((s) => s.addAttachments);
  const removeAttachment = useComposerStore((s) => s.removeAttachment);
  const references = useReferenceStore((s) => s.references);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const attachmentStaging = useAttachmentStaging({
    workspaceRoot,
    // Only images reach the daemon, so anything else is refused here instead of vanishing on send.
    imagesOnly: true,
    onStatus: (message, refused) => {
      if (refused) toast(message, "error");
    },
    onInsertInlineRefs: (refs) => {
      const editor = editorHandleRef.current;
      if (!refs.length || !editor) return false;
      editor.insertText(`${refs.join(" ")} `);
      return true;
    },
  });
  const stagedReadyAttachments = useMemo(
    () => toDaemonAttachments(attachmentStaging.stagedAttachments),
    [attachmentStaging.stagedAttachments],
  );
  const stagedImageReferences = useMemo(
    () =>
      attachmentStaging.stagedAttachments.filter(
        (attachment) =>
          attachment.kind === "image" && attachment.state === "ready" && Boolean(attachment.data),
      ),
    [attachmentStaging.stagedAttachments],
  );
  const hasOutgoingPayload =
    composer.trim().length > 0 ||
    attachments.length > 0 ||
    stagedReadyAttachments.length > 0 ||
    references.length > 0;
  /** Attachments with no reference chip, which the host draws as thumbnails. */
  const unrepresentedAttachments = useMemo(
    () =>
      attachments
        .map((attachment, index) => ({ attachment, index }))
        .filter(
          ({ attachment }) =>
            !attachment.id || !references.some((reference) => reference.id === attachment.id),
        ),
    [attachments, references],
  );

  const sendAction: ComposerSendAction = isWorking
    ? hasOutgoingPayload
      ? "queue"
      : "stop"
    : showGoalComposer
      ? "goal"
      : "send";
  const sendIsDisabled = !isWorking && (disabled || !hasOutgoingPayload);

  function submit() {
    if (isWorking && !hasOutgoingPayload) {
      onInterrupt();
      return;
    }
    if (showGoalComposer) {
      const text = composer.trim();
      if (!text) return;
      rememberPrompt(text);
      onCreateGoal(text);
      changeComposer("");
      return;
    }
    // Byte payloads and typed references stay paired, so pasted images stay in the transcript.
    if (stagedReadyAttachments.length > 0) {
      addAttachments(stagedReadyAttachments);
      useReferenceStore.getState().addReferences(stagedImageReferences.map(stagedImageReference));
    }
    attachmentStaging.clearAttachments();
    rememberPrompt(composer);
    onSubmit();
  }

  function onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (disabled) return;
    const target = event.currentTarget;
    // An IME confirms its composition with Enter; that is neither a send nor a pick.
    if (event.key === "Enter" && (event.nativeEvent.isComposing || event.keyCode === 229)) return;

    if (completion.items.length > 0) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        completionNav.move(event);
        return;
      }
      if (event.key === "Enter" || event.key === "Tab") {
        event.preventDefault();
        const item = completion.items[completionNav.activeIndex];
        if (item) onPickCompletion(item);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        completion.close();
        return;
      }
    }

    if (
      !event.shiftKey &&
      !event.altKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      completion.state.mode !== "slash-command"
    ) {
      const atStart = target.selectionStart === 0 && target.selectionEnd === 0;
      const atEnd =
        target.selectionStart === target.value.length &&
        target.selectionEnd === target.value.length;
      if (event.key === "ArrowUp" && atStart) {
        event.preventDefault();
        navigateHistory(-1);
        return;
      }
      if (event.key === "ArrowDown" && atEnd) {
        event.preventDefault();
        navigateHistory(1);
        return;
      }
    }

    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      submit();
    }
  }

  function insertDictation(spoken: string) {
    const handle = editorHandleRef.current;
    const value = handle ? handle.getValue() : composer;
    const selection = handle ? handle.getSelection() : { start: value.length, end: value.length };
    const plan = planDictationInsertion(value, selection, spoken);
    if (!plan) return;
    if (handle) {
      handle.replaceRange(plan.from, plan.to, plan.text, plan.caret);
      handle.focus();
    } else {
      changeComposer(`${value.slice(0, plan.from)}${plan.text}${value.slice(plan.to)}`);
    }
  }

  const onPaste = (
    event: ClipboardEvent<HTMLTextAreaElement>,
    otherwise: (event: ClipboardEvent<HTMLTextAreaElement>) => void,
  ) => pasteIntoComposer(disabled, event, attachmentStaging.handlePaste, otherwise);

  function openFilePicker() {
    fileInputRef.current?.click();
  }

  async function addFiles(files: FileList | null) {
    if (!files?.length) return;
    await addAttachmentFiles(files, attachments.length, addAttachments);
    if (fileInputRef.current) fileInputRef.current.value = "";
  }

  /** Removes a reference chip together with its byte payload. */
  function removeReference(id: string) {
    const index = attachments.findIndex((attachment) => attachment.id === id);
    if (index >= 0) removeAttachment(index);
    useReferenceStore.getState().removeReference(id);
  }

  function removeUnrepresented(id: string | undefined, index: number) {
    if (id) useReferenceStore.getState().removeReference(id);
    removeAttachment(index);
  }

  return {
    attachmentStaging,
    fileInputRef,
    openFilePicker,
    addFiles,
    references,
    unrepresentedAttachments,
    removeReference,
    removeUnrepresented,
    hasOutgoingPayload,
    sendAction,
    sendIsDisabled,
    submit,
    onKeyDown,
    onPaste,
    insertDictation,
  };
}
