import { foldService } from "@codemirror/language";
import type { EditorState, Extension } from "@codemirror/state";
import type { TxtCodeFormat } from "./txtFormats.js";

/** Lines scanned below a fold start before giving up, so folding stays cheap on very long files. */
const MAX_FOLD_SCAN_LINES = 5000;
const TAB_WIDTH = 4;

function indentWidth(text: string): number {
  let width = 0;
  for (const ch of text) {
    if (ch === " ") width += 1;
    else if (ch === "\t") width += TAB_WIDTH;
    else break;
  }
  return width;
}

/** Folds a block that is indented deeper than the line that opens it. Used for code and data files
 *  that have no grammar here (YAML, CSV, ...), so their blocks still fold. */
const indentFoldService = foldService.of((state: EditorState, lineStart: number) => {
  const line = state.doc.lineAt(lineStart);
  if (line.text.trim() === "") return null;
  const base = indentWidth(line.text);
  const lastLine = Math.min(state.doc.lines, line.number + MAX_FOLD_SCAN_LINES);
  let end = -1;
  for (let n = line.number + 1; n <= lastLine; n++) {
    const next = state.doc.line(n);
    if (next.text.trim() === "") continue;
    if (indentWidth(next.text) <= base) break;
    end = next.to;
  }
  return end === -1 ? null : { from: line.to, to: end };
});

/** Extensions the language pack does not list, mapped to a name it does. */
const NAME_ALIASES: Readonly<Record<string, string>> = {
  jsonc: "file.json",
  json5: "file.js",
  jsonl: "file.json",
  xhtml: "file.html",
  svg: "file.xml",
  zsh: "file.sh",
  fish: "file.sh",
  env: "file.properties",
  cfg: "file.ini",
  conf: "file.ini",
  config: "file.ini",
  svelte: "file.vue",
  astro: "file.html",
};

/** Colouring and folding for one code or data file. The language pack loads only the one grammar a
 *  file needs. A file it has no grammar for still folds by indentation. */
export async function loadTxtCodeColouring({
  colouring,
  fileName: name,
}: TxtCodeFormat): Promise<Extension[]> {
  if (colouring === "none") return [indentFoldService];
  const { LanguageDescription } = await import("@codemirror/language");
  const { languages } = await import("@codemirror/language-data");
  const extension = name.slice(name.lastIndexOf(".") + 1).toLowerCase();
  const language =
    LanguageDescription.matchFilename(languages, name) ??
    LanguageDescription.matchFilename(languages, NAME_ALIASES[extension] ?? name.toLowerCase());
  if (!language) return [indentFoldService];
  return [await language.load(), indentFoldService];
}
