import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import {
  createIngestClients,
  INGEST_AUTH_COMMANDS,
  INGEST_SETTINGS_COMMANDS,
  INGEST_SETTINGS_CONFLICT,
} from "../../src/queue/controllers/ingestClients.ts";

const crates = join(import.meta.dirname, "../../../../crates");
const rust = ["rightkit-ingest-tauri", "rightkit-tauri-shell"]
  .flatMap((crate) =>
    readdirSync(join(crates, crate, "src"), { recursive: true, encoding: "utf8" })
      .filter((file) => file.endsWith(".rs"))
      .map((file) => readFileSync(join(crates, crate, "src", file), "utf8")),
  )
  .join("\n");

/** Arguments of a Tauri command as the page names them; `optional` when Rust takes an `Option`. */
function rustArguments(command: string): Map<string, { optional: boolean }> {
  const at = rust.search(new RegExp(`#\\[(?:tauri::)?command[^\\]]*\\]\\s*(?:#\\[[^\\]]*\\]\\s*)*pub (?:async )?fn ${command}\\b`));
  assert.notEqual(at, -1, `the shell has no command ${command}`);
  const open = rust.indexOf("(", rust.indexOf(`fn ${command}`, at));
  const list = rust.slice(open + 1, rust.indexOf(") ", open));
  const found = new Map<string, { optional: boolean }>();
  // One entry per parameter: a comma inside `<...>` belongs to its type.
  for (const [parameter] of list.matchAll(/(?:<(?:[^<>]|<[^<>]*>)*>|[^,<])+/g)) {
    const [, name, type] = /^\s*(\w+):\s*([^]+)$/.exec(parameter) ?? [];
    if (!name || /State|AppHandle|Webview|Window|Channel/.test(type)) continue;
    found.set(name.replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase()), { optional: type.startsWith("Option<") });
  }
  return found;
}

function setup() {
  const calls: { command: string; args: Record<string, unknown> }[] = [];
  const picked: unknown[] = [];
  const heard: string[] = [];
  const clients = createIngestClients({
    pickFiles: async (options) => { picked.push(options); return ["/a.mp4"]; },
    pickSavePath: async () => "/out.txt",
    fileTypeName: "Files",
    historyPageSize: 40,
    invoke: async <T>(command: string, args: Record<string, unknown> = {}) => { calls.push({ command, args }); return undefined as T; },
    listen: async (event) => { heard.push(event); return () => {}; },
    fileUrl: (path) => `asset://${path}`,
  });
  return { calls, picked, heard, clients };
}

test("every call names a command of the shell and sends the arguments it takes", async () => {
  const { calls, clients } = setup();
  const { queue, workspace, pasteBar, signIn, detail, media } = clients;
  await queue.getJobs();
  await queue.addJobs(["a"], { action: "download", video: "p720" });
  await queue.addPastedImage("aa", "png");
  await queue.transcribeSavedMedia("1");
  await queue.removeJob("1");
  await queue.cancelJob("1");
  await queue.completeSignIn("x");
  await queue.releaseAuthBrowser("x");
  await workspace.getHistoryPage("c");
  await pasteBar.submitProfileImages("u");
  await pasteBar.submitPlaylist("u", { action: "download", audio: "best" });
  await signIn.signIn("x", "u");
  await signIn.importAuthCookies("x", "c");
  await signIn.importAuthFromBrowser("x", "edge");
  await signIn.openAuthUrlInBrowser("x", "edge", "u");
  await detail.getTranscript("1");
  await detail.getVariant("1", "srt");
  for (const action of ["openSource", "openTranscript", "revealTranscript", "openMedia", "revealMedia"] as const) await detail.fileAction(action, "1");
  await detail.saveTranscriptAs("1", "/out.txt", "txt");
  await media.preparePlayback({ id: "1", requestId: "r" });
  await media.cancelPlayback("r");
  await media.setFullscreen(true);
  await clients.doctor();
  await clients.completeOnboarding(false);
  assert.equal(calls.length, 28);
  for (const { command, args } of calls) {
    const takes = rustArguments(command);
    for (const name of Object.keys(args)) assert.ok(takes.has(name), `${command} takes no ${name}`);
    for (const [name, { optional }] of takes) assert.ok(optional || name in args, `${command} needs ${name}`);
  }
});

test("sign-in, file and settings calls reach their own command with their own values", async () => {
  const { calls, heard, clients } = setup();
  await clients.detail.onJobUpdate(() => {});
  assert.deepEqual(heard, ["job://update"]);
  await clients.queue.addJobs(["https://a/1"], { action: "download", video: "p720" });
  await clients.pasteBar.signIn("instagram", "https://a/1");
  await clients.signIn.importAuthFromBrowser("instagram", "edge");
  await clients.signIn.openAuthUrlInBrowser("instagram", "edge", "https://a/1");
  await clients.detail.saveTranscriptAs("7", "/out.srt", "srt");
  for (const action of ["openTranscript", "revealTranscript", "openMedia", "revealMedia"] as const) await clients.detail.fileAction(action, "7");
  assert.deepEqual(calls.map(({ command, args }) => [command, args]), [
    ["add_jobs", { inputs: ["https://a/1"], media: { action: "download", video: "p720" } }],
    ["sign_in", { platform: "instagram", url: "https://a/1" }],
    ["import_auth_from_browser", { platform: "instagram", browser: "edge" }],
    ["open_auth_url_in_browser", { platform: "instagram", browser: "edge", url: "https://a/1" }],
    ["save_transcript_as", { id: "7", dest: "/out.srt", format: "srt" }],
    ["open_file", { id: "7" }],
    ["reveal_in_folder", { id: "7" }],
    ["open_media_file", { id: "7" }],
    ["reveal_media_in_folder", { id: "7" }],
  ]);
  assert.equal(INGEST_AUTH_COMMANDS.test, "test_auth");
  assert.equal(INGEST_AUTH_COMMANDS.clear, "clear_auth");
  assert.equal(INGEST_SETTINGS_COMMANDS.bridgeSetKeychainSync, "pro_bridge_set_keychain_sync_enabled");
  assert.equal(INGEST_SETTINGS_COMMANDS.bridgeSetProResolution, "pro_bridge_set_pro_resolution_enabled");
});

test("the settings and account command names exist in the shell", () => {
  for (const command of [...Object.values(INGEST_SETTINGS_COMMANDS), ...Object.values(INGEST_AUTH_COMMANDS)]) rustArguments(command);
  assert.ok(rust.includes(`"${INGEST_SETTINGS_CONFLICT}"`));
});

test("a page address plays as it is; a file path goes through the shell's file address", () => {
  const { clients } = setup();
  assert.equal(clients.media.resolveSrc("https://a/b.mp4"), "https://a/b.mp4");
  assert.equal(clients.media.resolveSrc("/Users/a/b.mp4"), "asset:///Users/a/b.mp4");
  assert.equal(clients.media.resolveSrc("C:\\a\\b.mp4"), "asset://C:\\a\\b.mp4");
});

test("the file picker offers the accepted types under the host's name", async () => {
  const { picked, clients } = setup();
  assert.deepEqual(await clients.queue.pickFiles(), ["/a.mp4"]);
  const [{ filters }] = picked as [{ filters: { name: string; extensions: string[] }[] }];
  assert.equal(filters[0].name, "Files");
  assert.ok(filters[0].extensions.includes("pdf") && filters[0].extensions.includes("mp4"));
});
