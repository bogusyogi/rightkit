// Compose-form interaction (attachments, recipient autocomplete, snippets, AI) for the packaged
// compose view. The behaviour is the model's; this adds the packaged suggestion dropdown.
// The send-dispatch/undo lifecycle stays in useSend because it must outlive the compose drawer.
import { renderRecipientSuggestions } from "../components/RecipientSuggestions.js";
import { useComposeForm, type RecipientFieldName } from "../models/useComposeModel.js";

export function useCompose() {
  const { recipientSuggestions, ...form } = useComposeForm();
  /** The recipient-autocomplete dropdown for a field (or null when not active). */
  function recipSuggest(field: RecipientFieldName) {
    return renderRecipientSuggestions(recipientSuggestions(field));
  }
  return { ...form, recipSuggest };
}
