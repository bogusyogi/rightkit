// The rich-text compose body without presentation: the TipTap editor, the handle the compose flow
// drives it through, and a formatting toolbar's commands and keyboard behaviour.
import { useImperativeHandle, useRef, useState, type KeyboardEvent, type Ref } from "react";
import { useEditor, useEditorState } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit"; // bundles Bold/Italic/Underline/Strike/Link/lists in v3
import { Image } from "@tiptap/extension-image";
import { TextStyle } from "@tiptap/extension-text-style";
import { Color } from "@tiptap/extension-color";
import { FontFamily } from "@tiptap/extension-font-family";
import { Extension } from "@tiptap/core";
import { sanitizeHtml } from "../lib/html.js";
import { mailLabels } from "../lib/host.js";
import { showDialog } from "../hooks/dialog.js";
import { composeEdited, editorReady } from "../lib/composeSession.js";
import { useAppStore } from "../store/index.js";

/** Draws the editor: `<ComposeEditorContent editor={model.editor} />`. */
export { EditorContent as ComposeEditorContent } from "@tiptap/react";

/** Minimal inline extension: stores fontSize as a textStyle attribute. */
const FontSize = Extension.create({
  name: "fontSize",
  addOptions: () => ({ types: ["textStyle"] }),
  addGlobalAttributes() {
    return [
      {
        types: this.options.types,
        attributes: {
          fontSize: {
            default: null,
            parseHTML: (el) => el.style.fontSize || null,
            renderHTML: (a) => (a.fontSize ? { style: `font-size:${a.fontSize}` } : {}),
          },
        },
      },
    ];
  },
  addCommands() {
    return {
      setFontSize:
        (size: string) =>
        ({ chain }: { chain: any }) =>
          chain().setMark("textStyle", { fontSize: size }).run(),
      unsetFontSize:
        () =>
        ({ chain }: { chain: any }) =>
          chain().setMark("textStyle", { fontSize: null }).run(),
    } as any;
  },
});

/** Imperative surface the compose flow drives the editor through. Mirrors the
 *  operations the old contentEditable supported (read/insert/replace/focus). */
export interface ComposeEditorHandle {
  getHTML(): string;
  getText(): string;
  setHTML(html: string): void;
  insertHTML(html: string): void;
  focus(): void;
}

/** Choices a formatting toolbar offers. The values are written into the message. */
export const COMPOSE_HEADING_LEVELS = [1, 2, 3] as const;
export const COMPOSE_FONT_FAMILIES = ["Arial", "Georgia", "Times New Roman", "Courier New", "Verdana"] as const;
export const COMPOSE_FONT_SIZES = ["10px", "12px", "14px", "16px", "18px", "24px", "32px"] as const;
/** The sizes with what a select shows for each: the number without its unit. */
const FONT_SIZE_OPTIONS = COMPOSE_FONT_SIZES.map((value) => ({ value, label: value.replace("px", "") }));

export interface ComposeEditorOptions {
  initialHtml: string;
  /** Receives the handle; pass composeEditorRef so send, draft and snippets reach this editor. */
  ref?: Ref<ComposeEditorHandle>;
  /** Extra DOM attributes of the editable element, for example `class`. */
  attributes?: Record<string, string>;
}

/**
 * Pasted HTML is DOMPurify-sanitized; pasted images are embedded inline as data URLs. The parent
 * reads and writes content only through the handle.
 */
export function useComposeEditor({ initialHtml, ref, attributes }: ComposeEditorOptions) {
  const editor = useEditor({
    extensions: [
      StarterKit.configure({ link: { openOnClick: false, autolink: true } }),
      TextStyle,
      Color,
      FontFamily.configure({ types: ["textStyle"] }),
      FontSize,
      // Inline and data: images survive a reload of the body (pasted images, HTML signatures).
      Image.configure({ inline: true, allowBase64: true }),
    ],
    content: initialHtml,
    onCreate: ({ editor: created }) => {
      const compose = useAppStore.getState().compose;
      if (compose) editorReady(compose, created.getHTML());
    },
    onUpdate: () => composeEdited(),
    editorProps: {
      attributes: {
        ...attributes,
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": mailLabels().editorBody,
      },
      // Sanitize any pasted HTML before it enters the document.
      transformPastedHTML: (html) => sanitizeHtml(html),
      handlePaste: (_view, event) => {
        const items = Array.from(event.clipboardData?.items || []);
        const img = items.find((it) => it.kind === "file" && it.type.startsWith("image/"));
        if (!img) return false;
        const file = img.getAsFile();
        if (!file) return false;
        const reader = new FileReader();
        reader.onload = () => {
          const url = String(reader.result || "");
          if (url) editor?.chain().focus().setImage({ src: url }).run();
        };
        reader.readAsDataURL(file);
        return true; // we handled the image; stop default paste
      },
    },
  });

  useImperativeHandle(
    ref,
    (): ComposeEditorHandle => ({
      getHTML: () => editor?.getHTML() ?? "",
      getText: () => editor?.getText() ?? "",
      setHTML: (html) => editor?.commands.setContent(html),
      insertHTML: (html) => editor?.chain().focus().insertContent(html).run(),
      focus: () => editor?.chain().focus().run(),
    }),
    [editor]
  );

  // ARIA toolbar with roving tabindex: the bar is a SINGLE Tab stop (only the
  // active control is tabbable), ←/→ move between controls, and Tab moves on to
  // the editor body — so reaching the body from Subject is one Tab past the bar,
  // not a tab through every button.
  const toolbarRef = useRef<HTMLDivElement>(null);
  const colorInputRef = useRef<HTMLInputElement>(null);
  // What the selection has, as the selects' values; "" for a value they do not offer.
  const format = useEditorState({
    editor,
    selector: ({ editor: e }) => {
      const style = e?.getAttributes("textStyle") ?? {};
      const family = String(style.fontFamily ?? "").replace(/["']/g, "");
      return {
        heading: String(COMPOSE_HEADING_LEVELS.find((level) => e?.isActive("heading", { level })) ?? ""),
        fontFamily: COMPOSE_FONT_FAMILIES.find((f) => f === family) ?? "",
        fontSize: COMPOSE_FONT_SIZES.find((s) => s === style.fontSize) ?? "",
      };
    },
  });
  const [fmtActive, setFmtActive] = useState(0);

  // ←/→/Home/End move focus among the toolbar's controls (roving tabindex).
  function onToolbarKey(e: KeyboardEvent) {
    if (!["ArrowRight", "ArrowLeft", "Home", "End"].includes(e.key)) return;
    const items = Array.from(
      toolbarRef.current?.querySelectorAll<HTMLElement>("[data-fmt-item]") ?? []
    );
    if (items.length === 0) return;
    e.preventDefault();
    let next: number;
    if (e.key === "ArrowRight") next = (fmtActive + 1) % items.length;
    else if (e.key === "ArrowLeft") next = (fmtActive - 1 + items.length) % items.length;
    else if (e.key === "Home") next = 0;
    else next = items.length - 1;
    setFmtActive(next);
    items[next]?.focus();
  }

  /** Spread on the control at position `index` of the toolbar. */
  const itemProps = (index: number) => ({
    "data-fmt-item": true,
    tabIndex: index === fmtActive ? 0 : -1,
  });
  // Mouse down keeps the editor selection (no blur); Enter/Space activate a focused button.
  const buttonProps = (index: number, run: () => void | Promise<void> | boolean) => ({
    ...itemProps(index),
    onMouseDown: async (e: { preventDefault(): void }) => {
      e.preventDefault();
      await run();
    },
    onKeyDown: (e: KeyboardEvent) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        run();
      }
    },
  });

  const chain = () => editor!.chain().focus();

  return {
    editor,
    /** The commands below work only once this is true. */
    ready: !!editor,
    toolbar: {
      /** Spread on the toolbar element (give it role="toolbar" and a label). */
      props: { ref: toolbarRef, onKeyDown: onToolbarKey },
      itemProps,
      buttonProps,
      /** The same props without numbering by hand: each call takes the next position. Take a new
       *  one on every render and call it in the order the controls are drawn. */
      sequence() {
        let next = 0;
        return {
          itemProps: () => itemProps(next++),
          buttonProps: (run: () => void | Promise<void> | boolean) => buttonProps(next++, run),
        };
      },
    },
    fontSizes: FONT_SIZE_OPTIONS,
    /** A hidden `type="color"` input's ref; pickColor opens it. */
    colorInputRef,
    pickColor: () => colorInputRef.current?.click(),
    bold: () => chain().toggleBold().run(),
    italic: () => chain().toggleItalic().run(),
    underline: () => chain().toggleUnderline().run(),
    strike: () => chain().toggleStrike().run(),
    setColor: (color: string) => chain().setColor(color).run(),
    bulletList: () => chain().toggleBulletList().run(),
    orderedList: () => chain().toggleOrderedList().run(),
    blockquote: () => chain().toggleBlockquote().run(),
    format,
    async insertLink() {
      const url = await showDialog({ kind: "prompt", message: mailLabels().editorLinkPrompt });
      if (url && /^https?:\/\//i.test(url)) {
        chain().extendMarkRange("link").setLink({ href: url }).run();
      }
    },
    /** A select value: a level from COMPOSE_HEADING_LEVELS, or "" for a paragraph. */
    setHeading(value: string) {
      if (value) chain().setHeading({ level: Number(value) as 1 | 2 | 3 }).run();
      else chain().setParagraph().run();
    },
    setFontFamily(value: string) {
      if (value) chain().setFontFamily(value).run();
      else chain().unsetFontFamily().run();
    },
    /** "" removes the size. */
    setFontSize(value: string) {
      if (value) chain().setFontSize(value).run();
      else chain().unsetFontSize().run();
    },
    clearFormatting: () => chain().unsetAllMarks().clearNodes().run(),
  };
}
