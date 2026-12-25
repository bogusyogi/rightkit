import type { ConnectionProfile } from "@rightkit/agent-ui-core/state/connectionProfiles";
import type { ConnectionEditorState } from "./useConnectionSwitcher.js";

/** True when the connection editor has the fields a save needs; saving in flight is checked by the caller. */
export function canSubmitConnectionEditor(editor: ConnectionEditorState): boolean {
  if (!editor.name.trim() || !editor.normalizedBaseUrl.trim()) return false;
  return !(editor.authKind === "api_key_header" && !editor.authHeaderName.trim());
}

/** Which extra fields the chosen authentication asks for. */
export function connectionEditorFields(authKind: ConnectionEditorState["authKind"]) {
  return { headerName: authKind === "api_key_header", secret: authKind !== "none" };
}

/** What a profile's one-line summary is built from, with the state spelled as words. */
export function connectionProfileFacts(profile: Pick<ConnectionProfile, "state" | "models">) {
  return { state: profile.state.replaceAll("_", " "), modelCount: profile.models.length };
}

/** Only a profile this host owns directly can be edited or removed. */
export function isConnectionProfileEditable(profile: Pick<ConnectionProfile, "authority">): boolean {
  return profile.authority === "direct";
}

/** The pending action's key ends with the profile it works on. */
export function isConnectionProfileBusy(pendingAction: string | null | undefined, profileId: string): boolean {
  return pendingAction?.endsWith(profileId) ?? false;
}
