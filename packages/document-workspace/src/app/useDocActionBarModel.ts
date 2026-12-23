import { useSettings } from "@rightkit/document-core/settings/settings";
import { useNativeDocumentMenu } from "@rightkit/document-core/app/shell/nativeMenu";
import { documentMenuCommands, type DocumentMenuInput } from "./documentMenuModel.js";

/** The two editor preferences the View and Edit menus toggle. */
export function useDocActionBarModel(): {
  spellcheck: boolean;
  wordWrap: boolean;
  toggleSpellcheck: () => void;
  toggleWordWrap: () => void;
} {
  const { settings, update } = useSettings();
  return {
    spellcheck: settings.spellcheck,
    wordWrap: settings.wordWrap,
    toggleSpellcheck: () => update({ spellcheck: !settings.spellcheck }),
    toggleWordWrap: () => update({ wordWrap: !settings.wordWrap }),
  };
}

/** Publishes the document's menu commands to the macOS menu bar. Renders nothing. */
export function useNativeDocumentMenuModel(input: DocumentMenuInput): void {
  const prefs = useDocActionBarModel();
  useNativeDocumentMenu(
    documentMenuCommands({
      ...input,
      spellcheck: prefs.spellcheck,
      wordWrap: prefs.wordWrap,
      toggleSpellcheck: prefs.toggleSpellcheck,
      toggleWordWrap: prefs.toggleWordWrap,
    }),
  );
}
