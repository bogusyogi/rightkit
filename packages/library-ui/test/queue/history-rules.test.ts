import assert from "node:assert/strict";
import { test } from "node:test";
import { openJobSignIn, takesImportedCookies } from "../../src/queue/controllers/useJobSignIn.ts";
import { historyEmptyReason, loadedRowsNotice } from "../../src/queue/lib/historyPage.ts";
import { videoQualityOptions } from "../../src/queue/lib/mediaSelection.ts";
import { accountState, ingestDoctorChecks, speechRuntimeState } from "../../src/queue/lib/statusState.ts";
import { failedOf, fileBadgeCode } from "../../src/queue/lib/workspaceSources.ts";
import { findKeyDown, findPosition } from "../../src/reader/find.ts";
import { entitledAction, truncatedAtMinutes } from "../../src/queue/lib/transcriptActions.ts";

test("an empty list says why only once a load has ended well", () => {
  const list = { loading: false, error: null, shown: 0, query: "" };
  assert.equal(historyEmptyReason(list), "nothing-yet");
  assert.equal(historyEmptyReason({ ...list, query: "cat" }), "no-match");
  assert.equal(historyEmptyReason({ ...list, loading: true }), null);
  assert.equal(historyEmptyReason({ ...list, error: "failed" }), null);
  assert.equal(historyEmptyReason({ ...list, shown: 1 }), null);
});

test("the loaded-rows notice shows only while more pages wait", () => {
  const words = (n: number) => `${n} loaded`;
  assert.equal(loadedRowsNotice(40, false, words), null);
  assert.equal(loadedRowsNotice(100, true, words), "100 loaded");
});

test("a Pro action runs for an entitled reader and offers the upgrade to anyone else", () => {
  const run = () => {};
  const upgrade = () => {};
  assert.deepEqual(entitledAction(true, run, upgrade), { offersUpgrade: false, onClick: run });
  assert.deepEqual(entitledAction(false, run, upgrade), { offersUpgrade: true, onClick: upgrade });
});

test("a cut transcript states its stop in whole minutes", () => {
  assert.equal(truncatedAtMinutes({ truncated_at_s: 1800 }), 30);
  assert.equal(truncatedAtMinutes({ truncated_at_s: 0 }), 0);
  assert.equal(truncatedAtMinutes({ truncated_at_s: null }), null);
  assert.equal(truncatedAtMinutes({}), null);
});

test("a job's sign-in is opened with its own link and a failure is reported", async () => {
  const calls: string[][] = [];
  const errors: string[] = [];
  const client = {
    signIn: (platform: string, url: string) => {
      calls.push([platform, url]);
      return Promise.reject("no browser");
    },
  };
  openJobSignIn(client, { needs_auth: null, input: "a" }, (m) => errors.push(m));
  openJobSignIn(client, { needs_auth: "instagram", input: "b" }, (m) => errors.push(m));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(calls, [["instagram", "b"]]);
  assert.deepEqual(errors, ["no browser"]);
});

test("cookie import is offered for Instagram as the engine names it", () => {
  assert.equal(takesImportedCookies("Instagram"), true);
  assert.equal(takesImportedCookies("instagram"), true);
  assert.equal(takesImportedCookies("YouTube"), false);
  assert.equal(takesImportedCookies(null), false);
});

test("4K and source quality are locked without Pro", () => {
  const locked = (pro: boolean) => videoQualityOptions(pro).filter((o) => o.locked).map((o) => o.value);
  assert.deepEqual(locked(false), ["p2160", "source"]);
  assert.deepEqual(locked(true), []);
});

test("an account row is checking until its status arrives", () => {
  assert.equal(accountState(undefined), "checking");
  const account = { platform: "x", profile_dir: "", profile_present: false, exported_cookies_present: false };
  assert.equal(accountState(account), "signed-out");
  assert.equal(accountState({ ...account, profile_present: true, exported_cookies_present: true }), "signed-in");
});

test("the speech row keeps the last report while a new one loads", () => {
  assert.equal(speechRuntimeState(null, true), "checking");
  assert.equal(speechRuntimeState(null, false), "unreported");
  const report = { tdt_model_ok: true } as Parameters<typeof speechRuntimeState>[0];
  assert.equal(speechRuntimeState(report, true), "running");
});

test("a failed queue job is marked, a saved item is not", () => {
  type Source = Parameters<typeof failedOf>[0];
  assert.equal(failedOf({ type: "queue", job: { stage: "error" } } as Source), true);
  assert.equal(failedOf({ type: "history" } as Source), false);
});

test("a file badge shows up to four letters of the extension", () => {
  assert.equal(fileBadgeCode("docx"), "DOCX");
  assert.equal(fileBadgeCode("pages"), "PAGE");
  assert.equal(fileBadgeCode(undefined), "TXT");
});

test("a find field steps on Enter and closes on Escape without the window seeing it", () => {
  const seen: unknown[] = [];
  const press = (key: string, shiftKey = false) =>
    findKeyDown(
      { key, shiftKey, preventDefault: () => seen.push("default"), stopPropagation: () => seen.push("stop") },
      { onStep: (delta) => seen.push(delta), onClose: () => seen.push("close") },
    );
  press("Enter");
  press("Enter", true);
  press("Escape");
  press("a");
  assert.deepEqual(seen, ["default", 1, "default", -1, "default", "stop", "close"]);
});

test("the find position counts from one and is absent for an empty query", () => {
  assert.equal(findPosition("  ", 3, 0), null);
  assert.deepEqual(findPosition("ab", 0, 0), { current: 0, total: 0 });
  assert.deepEqual(findPosition("ab", 3, 1), { current: 2, total: 3 });
});

test("doctor checks keep the host's order and read their own report field", () => {
  const names = { ffmpeg: "F", ocr: "O", directml: "D", model: "M", ort: "R", ytdlp: "Y", cookies: "C" };
  const report = { ffmpeg: true, directml: false, model_ok: true, ort_dylib_ok: false, ytdlp: true, cookies_present: false, notes: [] };
  assert.deepEqual(
    ingestDoctorChecks(names).map(([id, , pass]) => [id, pass(report)]),
    [["ffmpeg", true], ["ocr", false], ["directml", false], ["model", true], ["ort", false], ["ytdlp", true], ["cookies", false]],
  );
});
