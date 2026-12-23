import { useComposerStore } from "@rightkit/agent-ui-core/state/composerStore";
import { useReferenceStore } from "@rightkit/agent-ui-core/state/referenceStore";
import type { useQueuedMessages } from "../useQueuedMessages.js";

type EditedMessage = Parameters<
  Parameters<typeof useQueuedMessages>[0]["onEditQueuedMessage"]
>[0];

/** Puts a queued message's text, attachments and references back into the composer. */
export function restoreQueuedMessage(message: EditedMessage) {
  useComposerStore.getState().setComposer(message.text);
  useComposerStore.getState().setAttachments(message.attachments ?? []);
  useReferenceStore.getState().clear();
  useReferenceStore.getState().addReferences(
    (message.references ?? []).map((reference) => {
      const attachment = message.attachments?.find((item) => item.id === reference.id);
      return {
        ...reference,
        ...(attachment
          ? { previewUrl: `data:${attachment.mimeType};base64,${attachment.data}` }
          : {}),
      };
    }),
  );
}
