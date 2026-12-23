import {
  type CustomizableShortcutAction,
  type ShortcutCategory,
} from "@rightkit/agent-ui-core/lib/shortcuts/schema";
import ShortcutRecordingDialog from "./ShortcutRecordingDialog.js";
import { type ShortcutOverrides } from "./shortcutOverrides.js";
import { useShortcutSettings } from "./useShortcutSettings.js";
export { SHORTCUT_OVERRIDES_STORAGE_KEY, SHORTCUT_OVERRIDES_CHANGED_EVENT, type ShortcutOverrides, readShortcutOverrides, writeShortcutOverrides } from "./shortcutOverrides.js";

/** Fired on `window` after this window writes overrides, so the live registry re-syncs (other windows get `storage`). */

export interface KeyboardShortcutsSettingsProps {
  initialOverrides?: ShortcutOverrides;
  onOverridesChange?: (overrides: ShortcutOverrides) => void;
}

const CATEGORIES: ShortcutCategory[] = ["session", "models", "panels", "navigation", "application"];

function labelForAction(action: CustomizableShortcutAction): string {
  return action.id.split("_").map((part) => part[0].toUpperCase() + part.slice(1)).join(" ");
}

function categoryLabel(category: ShortcutCategory): string {
  return category[0].toUpperCase() + category.slice(1);
}

function shortcutLabel({ formatted, takesDigit }: { formatted: string; takesDigit: boolean }): string {
  return takesDigit ? `${formatted} + digit` : formatted;
}

export default function KeyboardShortcutsSettings({
  initialOverrides = {},
  onOverridesChange,
}: KeyboardShortcutsSettingsProps) {
  const { actions, shortcutOverrides, editingAction, setEditingAction, save, resetOne, resetAll, displayFor } =
    useShortcutSettings({ initialOverrides, onOverridesChange });

  return (
    <section className="flex max-w-[720px] flex-col gap-5 p-6" aria-label="Keyboard shortcuts settings">
      <div>
        <h3 className="text-[16px] font-bold text-text">Keyboard shortcuts</h3>
        <p className="mt-1 text-[13px] text-text-2">Remap application commands and review conflicts before saving.</p>
      </div>
      {CATEGORIES.map((category, index) => {
        const categoryActions = actions.filter((action) => action.category === category);
        if (categoryActions.length === 0) return null;
        return (
          <section key={category} className={`grid gap-2 ${index === 0 ? "" : "border-t border-line pt-5"}`}>
            <div className="flex items-center justify-between gap-3">
              <h4 className="text-[13px] font-semibold text-text">{categoryLabel(category)}</h4>
              {index === 0 ? (
                <button
                  type="button"
                  className="inline-flex h-8 items-center rounded-lg border border-line bg-transparent px-3 text-[12px] text-text-2 cursor-pointer hover:bg-panel-2 hover:text-text"
                  onClick={resetAll}
                >
                  Reset all
                </button>
              ) : null}
            </div>
            <div className="grid gap-2">
              {categoryActions.map((action) => (
                <div key={action.id} className="flex min-h-9 items-center justify-between gap-3 rounded-lg border border-line bg-panel px-3 py-2">
                  <span className="min-w-0 text-[12px] text-text-2">{labelForAction(action)}</span>
                  <div className="flex shrink-0 items-center gap-2">
                    <kbd className="min-w-24 rounded-md border border-line bg-bg px-2 py-1 text-center text-[11px] font-mono text-text">
                      {shortcutLabel(displayFor(action))}
                    </kbd>
                    <button
                      type="button"
                      className="inline-flex h-8 items-center rounded-lg border border-line bg-transparent px-3 text-[12px] text-text-2 cursor-pointer hover:bg-panel-2 hover:text-text"
                      onClick={() => setEditingAction(action)}
                    >
                      Edit
                    </button>
                    {action.id in shortcutOverrides ? (
                      <button
                        type="button"
                        className="inline-flex h-8 items-center rounded-lg border border-transparent bg-transparent px-2 text-[12px] text-text-3 cursor-pointer hover:text-text"
                        onClick={() => resetOne(action.id)}
                      >
                        Reset
                      </button>
                    ) : null}
                  </div>
                </div>
              ))}
            </div>
          </section>
        );
      })}
      <ShortcutRecordingDialog
        action={editingAction}
        overrides={shortcutOverrides}
        onSave={save}
        onOpenChange={(open) => {
          if (!open) setEditingAction(null);
        }}
      />
    </section>
  );
}
