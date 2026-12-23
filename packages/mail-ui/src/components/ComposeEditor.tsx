// TipTap-based rich-text body for compose with its formatting toolbar. The behaviour is
// useComposeEditor's.
import { forwardRef } from "react";
import { IconButton, Input } from "@rightkit/react-shell/react";
import {
  COMPOSE_FONT_FAMILIES,
  COMPOSE_FONT_SIZES,
  COMPOSE_HEADING_LEVELS,
  ComposeEditorContent,
  useComposeEditor,
  type ComposeEditorHandle,
} from "../models/useComposeEditor.js";

export type { ComposeEditorHandle } from "../models/useComposeEditor.js";

type Props = { initialHtml: string };

export const ComposeEditor = forwardRef<ComposeEditorHandle, Props>(function ComposeEditor(
  { initialHtml },
  ref
) {
  const model = useComposeEditor({ initialHtml, ref, attributes: { class: "compose-text" } });

  // A toolbar button. `idx` is its position for roving tabindex.
  const btn = (idx: number, label: React.ReactNode, title: string, run: () => void | Promise<void> | boolean) => (
    <IconButton
      type="button"
      label={title}
      {...model.toolbar.buttonProps(idx, run)}
    >
      {label}
    </IconButton>
  );

  return (
    <>
      <div
        className="compose-format"
        role="toolbar"
        aria-label="Formatting"
        {...model.toolbar.props}
      >
        {model.ready && (
          <>
            {btn(0, <b>B</b>, "Bold", model.bold)}
            {btn(1, <i>I</i>, "Italic", model.italic)}
            {btn(2, <u>U</u>, "Underline", model.underline)}
            {btn(3, <s>S</s>, "Strikethrough", model.strike)}
            {btn(4, "A", "Text color", model.pickColor)}
            <Input
              ref={model.colorInputRef}
              type="color"
              hidden
              tabIndex={-1}
              onChange={(e) => model.setColor(e.target.value)}
            />
            <span className="fmt-sep" />
            {btn(5, "•", "Bulleted list", model.bulletList)}
            {btn(6, "1.", "Numbered list", model.orderedList)}
            {btn(7, "Link", "Insert link", model.insertLink)}
            <span className="fmt-sep" />
            {btn(8, "❝", "Blockquote", model.blockquote)}
            <span className="fmt-sep" />
            <select
              className="fmt-select"
              {...model.toolbar.itemProps(9)}
              defaultValue=""
              onChange={(e) => model.setHeading(e.target.value)}
              title="Heading"
            >
              <option value="">¶</option>
              {COMPOSE_HEADING_LEVELS.map((level) => (
                <option key={level} value={level}>{`H${level}`}</option>
              ))}
            </select>
            <select
              className="fmt-select"
              {...model.toolbar.itemProps(10)}
              defaultValue=""
              onChange={(e) => model.setFontFamily(e.target.value)}
              title="Font family"
            >
              <option value="">Font</option>
              {COMPOSE_FONT_FAMILIES.map((family) => (
                <option key={family} value={family}>{family}</option>
              ))}
            </select>
            <select
              className="fmt-select"
              {...model.toolbar.itemProps(11)}
              defaultValue=""
              onChange={(e) => model.setFontSize(e.target.value)}
              title="Font size"
            >
              <option value="">Size</option>
              {COMPOSE_FONT_SIZES.map((size) => (
                <option key={size} value={size}>{size.replace("px", "")}</option>
              ))}
            </select>
            <span className="fmt-sep" />
            {btn(12, "Clear", "Clear formatting", model.clearFormatting)}
          </>
        )}
      </div>
      <ComposeEditorContent editor={model.editor} />
    </>
  );
});
