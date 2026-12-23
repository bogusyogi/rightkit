import type { LspServerDraft, LspServerSave, LspServerStatus, LspStatusView, LspWorkspaceServer } from "./types.js";

/** The form rows for the entries of `lsp.json`. None is `typed`: the file came with the workspace. */
export function lspDraftFromStatus(status: LspStatusView): LspServerDraft[] {
  return status.servers.filter((server) => server.configuredPath).map(entryOf);
}

/** What Save sends: the rows the user typed in are approved by it, rows from the file are not. */
export function lspServersToSave(draft: LspServerDraft[]): LspServerSave[] {
  return draft
    .map(({ typed, language, extensions, serverPath, serverArgs }) => ({
      language: language.trim(),
      extensions: extensions.map((ext) => ext.trim()).filter(Boolean),
      serverPath: serverPath.trim(),
      serverArgs: serverArgs.map((arg) => arg.trim()).filter(Boolean),
      approved: typed === true,
    }))
    .filter((server) => server.language && server.serverPath);
}

/** What Allow on one shown entry sends: the file's entries as shown, with only that one approved. */
export function lspServersToAllow(status: LspStatusView, language: string): LspServerSave[] {
  return status.servers
    .filter((server) => server.configuredPath)
    .map((server) => ({
      ...entryOf(server),
      approved: server.language === language && server.source === "approval-needed",
    }));
}

/** The language two rows share, if any: the server keeps one entry for each language in view. */
export function lspRepeatedLanguage(servers: LspServerSave[]): string | null {
  const names = servers.map((server) => server.language);
  return names.find((name, index) => names.indexOf(name) !== index) ?? null;
}

/** Whether two answers show the same entries of `lsp.json`. */
export function sameLspEntries(a: LspStatusView, b: LspStatusView): boolean {
  return JSON.stringify(lspDraftFromStatus(a)) === JSON.stringify(lspDraftFromStatus(b));
}

/** Program and arguments as one line that hides nothing. A part that is not plain is quoted; every
 * character in it other than printable ASCII and the common accented Latin letters is written as an
 * escape, so an invisible, reordering or look-alike character shows. */
export function lspCommandText(program: string, args: string[] = []): string {
  return [program, ...args].map(partText).join(" ");
}

function entryOf(server: LspServerStatus): LspWorkspaceServer {
  return {
    language: server.language,
    extensions: server.extensions,
    serverPath: server.configuredPath ?? "",
    serverArgs: server.serverArgs,
  };
}

function partText(part: string): string {
  if (/^[\w@%+=:,./\\~-]+$/.test(part)) return part;
  const text = part
    .replace(/\\(?=u\{|"|$)/g, "\\\\")
    .replace(/"/g, '\\"')
    .replace(/[^\x20-\x7e\u00c0-\u017f]/gu, (char) => `\\u{${(char.codePointAt(0) ?? 0).toString(16)}}`);
  return `"${text}"`;
}
