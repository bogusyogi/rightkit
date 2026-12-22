import { SegmentedControl, Toggle } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "@rightkit/settings-ui";
import { useSettings } from "@rightkit/document-core/settings/settings";

export function EditorSection() {
  const { settings, update, reset } = useSettings();

  return (
    <>
      <SettingsGroup title="Writing">
        <SettingRow label="Source size" description="Text size in the source view." stacked>
          <SegmentedControl
            label="Source size"
            options={[
              { value: "11", label: "small", title: "Small source editor size (11px)" },
              { value: "12", label: "normal", title: "Normal source editor size (12px)" },
              { value: "14", label: "large", title: "Large source editor size (14px)" },
              { value: "16", label: "x-large", title: "Extra large source editor size (16px)" },
            ]}
            value={String(settings.sourceFontSizePx)}
            onChange={(v) => update({ sourceFontSizePx: Number(v) })}
          />
        </SettingRow>
        <SettingRow label="Spell check">
          <Toggle
            label="Spell check"
            checked={settings.spellcheck}
            onChange={(spellcheck) => update({ spellcheck })}
          />
        </SettingRow>
        <SettingRow label="Word wrap">
          <Toggle
            label="Word wrap"
            checked={settings.wordWrap}
            onChange={(wordWrap) => update({ wordWrap })}
          />
        </SettingRow>
      </SettingsGroup>

      <SettingsGroup title="Saving">
        <SettingRow
          label="Auto save"
          description="Save file-backed edits after you pause. Untitled drafts wait for their first Save."
        >
          <Toggle
            label="Auto save"
            checked={settings.autoSave}
            onChange={(autoSave) => update({ autoSave })}
          />
        </SettingRow>
        <SettingRow
          label="Format on save"
          description="Reindent Markdown & HTML source when you save."
        >
          <Toggle
            label="Format on save"
            checked={settings.formatOnSave}
            onChange={(formatOnSave) => update({ formatOnSave })}
          />
        </SettingRow>
      </SettingsGroup>

      <SettingsGroup title="Display">
        <SettingRow
          label="Safe Markdown HTML"
          description="Render only sanitized local HTML. Source remains unchanged."
        >
          <Toggle
            label="Safe Markdown HTML"
            checked={settings.markdownSafeHtml}
            onChange={(markdownSafeHtml) => update({ markdownSafeHtml })}
          />
        </SettingRow>
        <SettingRow label="Motion" description="System follows your OS reduced-motion setting." stacked>
          <SegmentedControl
            label="Motion"
            options={[
              { value: "system", label: "system", title: "Motion follows system" },
              { value: "reduce", label: "reduced", title: "Reduce motion" },
              { value: "full", label: "full", title: "Full motion" },
            ]}
            value={settings.motion}
            onChange={(v) => update({ motion: v })}
          />
        </SettingRow>
      </SettingsGroup>

      <button
        type="button"
        onClick={reset}
        className="vr-press vr-focus rounded px-2 py-1.5 font-sans text-xs text-muted-2 hover:bg-panel-2 hover:text-paper"
      >
        Reset to defaults
      </button>
    </>
  );
}
