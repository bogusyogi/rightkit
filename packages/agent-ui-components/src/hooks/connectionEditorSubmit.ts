import type { ConnectionEditorState } from "./useConnectionSwitcher.js";

/** True when the connection editor has the fields a save needs; saving in flight is checked by the caller. */
export function canSubmitConnectionEditor(editor: ConnectionEditorState): boolean {
  if (!editor.name.trim() || !editor.normalizedBaseUrl.trim()) return false;
  return !(editor.authKind === "api_key_header" && !editor.authHeaderName.trim());
}
