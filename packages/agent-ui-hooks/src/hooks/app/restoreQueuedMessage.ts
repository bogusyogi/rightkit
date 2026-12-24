import { useComposerStore } from "@rightkit/agent-ui-core/state/composerStore";
import { useReferenceStore } from "@rightkit/agent-ui-core/state/referenceStore";
import type { useQueuedMessages } from "../useQueuedMessages.js";
import { prependToDraft } from "./prependToDraft.js";

type EditedMessage = Parameters<
  Parameters<typeof useQueuedMessages>[0]["onEditQueuedMessage"]
>[0];

/** Puts a queued message's text, attachments and references back into the composer, keeping the draft. */
export function restoreQueuedMessage(message: EditedMessage) {
  prependToDraft(message.text);
  const { attachments, setAttachments } = useComposerStore.getState();
  setAttachments([...(message.attachments ?? []), ...attachments]);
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
