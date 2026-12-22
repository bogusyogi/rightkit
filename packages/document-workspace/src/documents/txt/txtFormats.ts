/** Per-file presentation profile for the text formats the app opens. Pure: reads the path only and
 *  never touches file content, so the original text is never altered by choosing a view. */

/** How a code or data file is coloured: by CodeMirror's language pack, looked up by file name, or
 *  (`none`) not at all. */
export type TxtCodeColouring = "by-name" | "none";

/** Line numbers, folding and (when available) colouring for code and data files. */
export interface TxtCodeFormat {
  colouring: TxtCodeColouring;
  /** The file's own name, without its folder: what the language pack is asked for. */
  fileName: string;
}

/** `text`: plain text. `log`: plain text that can follow a growing file. `delimited`: CSV/TSV table.
 *  `json`: JSON tree. */
export type TxtKind = "text" | "log" | "delimited" | "json";

export interface TxtProfile {
  kind: TxtKind;
  /** Field separator for `delimited`; empty otherwise. */
  delimiter: string;
  /** Null for plain text and logs. */
  code: TxtCodeFormat | null;
}

/** Code and data files: line numbers, folding, and colouring when the language pack knows the name. */
const CODE_OR_DATA = new Set([
  "js",
  "mjs",
  "cjs",
  "jsx",
  "ts",
  "mts",
  "cts",
  "tsx",
  "html",
  "htm",
  "xhtml",
  "xml",
  "svg",
  "jsonc",
  "json5",
  "jsonl",
  "ndjson",
  "py",
  "rb",
  "php",
  "java",
  "kt",
  "kts",
  "c",
  "h",
  "cpp",
  "cc",
  "cxx",
  "hpp",
  "cs",
  "go",
  "rs",
  "swift",
  "sh",
  "bash",
  "zsh",
  "fish",
  "ps1",
  "bat",
  "css",
  "scss",
  "sass",
  "less",
  "yaml",
  "yml",
  "toml",
  "ini",
  "cfg",
  "conf",
  "config",
  "properties",
  "env",
  "sql",
  "vue",
  "svelte",
  "astro",
]);

function extensionOf(path: string): string {
  const name = path.split(/[\\/]/).pop() ?? path;
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function txtProfileForPath(path: string): TxtProfile {
  const ext = extensionOf(path);
  const fileName = path.split(/[\\/]/).pop() ?? path;
  if (ext === "csv") return { kind: "delimited", delimiter: ",", code: { colouring: "none", fileName } };
  if (ext === "tsv") return { kind: "delimited", delimiter: "\t", code: { colouring: "none", fileName } };
  if (ext === "json") return { kind: "json", delimiter: "", code: { colouring: "by-name", fileName } };
  if (ext === "log") return { kind: "log", delimiter: "", code: null };
  if (CODE_OR_DATA.has(ext)) {
    return { kind: "text", delimiter: "", code: { colouring: "by-name", fileName } };
  }
  return { kind: "text", delimiter: "", code: null };
}
