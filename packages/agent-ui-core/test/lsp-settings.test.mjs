import assert from "node:assert/strict";
import { test } from "node:test";
import {
  lspCommandText,
  lspDraftFromStatus,
  lspRepeatedLanguage,
  lspServersToAllow,
  lspServersToSave,
  sameLspEntries,
} from "../src/lib/lspSettings.ts";

const row = (language, over = {}) => ({
  language,
  executable: "",
  extensions: [language],
  configuredPath: `./tools/${language}-server`,
  serverArgs: ["--stdio"],
  source: "approval-needed",
  available: false,
  ...over,
});
const status = (...servers) => ({
  workspaceRoot: "/work",
  configPath: "/work/lsp.json",
  fallbackEnabled: true,
  discoveredAllowed: false,
  servers,
});

test("Save approves only the rows the user typed in", () => {
  const fromFile = lspDraftFromStatus(status(row("rust"), row("go")));
  const typed = { language: "zig", extensions: ["zig"], serverPath: "zls", serverArgs: [], typed: true };
  const saved = lspServersToSave([...fromFile, typed]);
  assert.deepEqual(
    saved.map((server) => [server.language, server.approved]),
    [["rust", false], ["go", false], ["zig", true]],
  );
});

test("a row from the file stays unapproved after an edit and after a claim in the file", () => {
  const [file] = lspDraftFromStatus(status(row("rust", { typed: true, approved: true })));
  const saved = lspServersToSave([{ ...file, serverPath: "rust-analyzer" }, { ...file, approved: true }]);
  assert.deepEqual(saved.map((server) => server.approved), [false, false]);
});

test("Allow approves the one entry that was shown and keeps the others as they are", () => {
  const shown = status(row("rust"), row("go"), row("python", { configuredPath: null, source: "not-allowed" }));
  assert.deepEqual(lspServersToAllow(shown, "go"), [
    { language: "rust", extensions: ["rust"], serverPath: "./tools/rust-server", serverArgs: ["--stdio"], approved: false },
    { language: "go", extensions: ["go"], serverPath: "./tools/go-server", serverArgs: ["--stdio"], approved: true },
  ]);
});

test("the shown command hides no argument border and no invisible character", () => {
  assert.equal(lspCommandText("./run.sh", ["--stdio"]), "./run.sh --stdio");
  assert.equal(lspCommandText("./run.sh", ["a b", 'say "x"', ""]), './run.sh "a b" "say \\"x\\"" ""');
  assert.equal(lspCommandText("run\u202egnp.sh", ["a\nb"]), '"run\\u{202e}gnp.sh" "a\\u{a}b"');
  assert.equal(lspCommandText("rust\u034f-analyzer"), '"rust\\u{34f}-analyzer"');
  assert.equal(lspCommandText("rust\\u{34f}-analyzer"), '"rust\\\\u{34f}-analyzer"');
  assert.equal(lspCommandText("r\u0443st"), '"r\\u{443}st"');
  assert.equal(lspCommandText("C:\\J\u00f6rg\\my tools\\"), '"C:\\J\u00f6rg\\my tools\\\\"');
});

test("an entry that changed since it was shown is noticed", () => {
  const shown = status(row("rust"));
  assert.equal(sameLspEntries(shown, status(row("rust", { source: "workspace-config" }))), true);
  assert.equal(sameLspEntries(shown, status(row("rust", { serverArgs: ["--stdio", "--eval"] }))), false);
  assert.equal(sameLspEntries(shown, status(row("rust", { extensions: ["py"] }))), false);
  assert.equal(sameLspEntries(shown, status(row("rust"), row("go"))), false);
});

test("two rows for one language are named", () => {
  const rows = lspDraftFromStatus(status(row("rust"), row("go")));
  assert.equal(lspRepeatedLanguage(lspServersToSave(rows)), null);
  assert.equal(lspRepeatedLanguage(lspServersToSave([...rows, { ...rows[0], language: " rust ", typed: true }])), "rust");
});
