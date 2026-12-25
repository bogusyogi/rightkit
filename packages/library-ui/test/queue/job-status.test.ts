import assert from "node:assert/strict";
import { test } from "node:test";
import type { DisplayJob } from "../../src/queue/contract.ts";
import { engineText, jobStatusText, sourceName, type JobStatusLabels, type SourceNames } from "../../src/queue/lib/jobStatus.ts";

const LABELS: JobStatusLabels = {
  stages: {
    queued: "Wartet", detecting: "Prüft", downloading: "Lädt", fetched: "Geladen", transcribing: "Schreibt",
    writing: "Speichert", done: "Fertig", error: "Fehler", cancelled: "Abgebrochen",
  },
  errors: {
    needs_auth: "Anmelden", blocked: "Gesperrt", rate_limited: "Zu viele", no_media: "Keine Medien",
    no_text_layer: "Kein Text", unsupported: "Unbekannt", timeout: "Zu langsam", cancelled: "Abgebrochen", other: "Fehler",
  },
  downloadingVideo: "Lädt Video",
  downloadingAudio: "Lädt Ton",
  phases: { downloading: "Holt", merging: "Fügt zusammen", transcribing: "Schreibt", saving: "Sichert" },
  downloader: "Ladeprogramm",
};
const job = (over: Partial<DisplayJob>): DisplayJob =>
  ({ id: "1", input: "https://x.com/a/status/1", kind: "video_url", stage: "queued", pct: 0, ...over });
const text = (over: Partial<DisplayJob>) => jobStatusText(job(over), LABELS);

test("an ended job shows its outcome, never its last message or progress", () => {
  assert.equal(text({ stage: "error", error_kind: "timeout", msg: "merging", pct: 40 }), "Zu langsam");
  assert.equal(text({ stage: "error" }), "Fehler");
  assert.equal(text({ stage: "done", msg: "saving", pct: 100 }), "Fertig");
  assert.equal(text({ stage: "cancelled", pct: 12 }), "Abgebrochen");
});

test("a running job shows the requested output before the engine's message", () => {
  const video = { action: "both", video: "p1080" } as const;
  assert.equal(text({ stage: "downloading", media: video, msg: "merging", pct: 7 }), "Lädt Video 7%");
  assert.equal(text({ stage: "downloading", media: { action: "download", audio: "best" } }), "Lädt Ton");
  assert.equal(text({ stage: "transcribing", msg: "saving", pct: 3 }), "Schreibt 3%");
});

test("engine phase messages use the host's words; other messages pass through", () => {
  assert.equal(text({ stage: "downloading", msg: "Merging" }), "Fügt zusammen");
  assert.equal(text({ stage: "downloading", msg: "download 45.2%" }), "Holt 45.2%");
  assert.equal(text({ stage: "detecting", msg: "yt-dlp is busy" }), "Ladeprogramm is busy");
  assert.equal(text({ stage: "detecting", msg: "constructor" }), "constructor");
  assert.equal(engineText("YT-DLP failed", "$& tool"), "$& tool failed");
});

test("a source is named by its file type, then its audio host, then its kind", () => {
  const names = {
    kinds: { local_file: "Datei", media_url: "Ton" },
    audioHosts: { "soundcloud.com": "SoundCloud" },
    localFiles: { image: "Bild", pdf: "PDF-Datei" },
  } as unknown as SourceNames;
  assert.equal(sourceName("local_file", "/a/b.PNG", names), "Bild");
  assert.equal(sourceName("local_file", "/a/b.pdf", names), "PDF-Datei");
  assert.equal(sourceName("local_file", "/a/b.mp3", names), "Datei");
  assert.equal(sourceName("media_url", "https://soundcloud.com/a/b", names), "SoundCloud");
  assert.equal(sourceName("media_url", "https://example.com/a.mp3", names), "Ton");
});
