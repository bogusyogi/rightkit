import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { HOST_ROWS } from "./admission-host.mjs";
import { SIGNING_AGENT_RUNTIME_FILES, staleSigningAgentFiles } from "./signing-agent-install.mjs";

const row = (id) => HOST_ROWS.find((r) => r.id === id);

test("admission refuses a package run on a machine without the leak scan's private blocklist, before the build starts", () => {
  const missing = row("host-hardening-blocklist").run({ env: {}, hardeningBlocklistPath: "/nonexistent/hardening-blocklist.json" });
  assert.ok(Array.isArray(missing) && /private blocklist is missing: put it at \/nonexistent/.test(missing[0]), JSON.stringify(missing));
  assert.equal(row("host-hardening-blocklist").run({ env: {}, loadHardeningBlocklist: () => ({ content: [1], paths: [] }) }), undefined);
  assert.ok(row("host-hardening-blocklist").run({ env: { RK_ADMISSION_STAGE: "compile" } }).notRun, "not asked at compile");
});

test("build-app is not asked for the Windows signing host or the blocklist, but is asked for Mac signing; package and doctor ask all", () => {
  const build = { RK_ADMISSION_STAGE: "build" };
  assert.ok(row("host-hardening-blocklist").run({ env: build }).notRun, "blocklist not asked at build-app");
  const unsigned = row("host-signing-mac").run({ platform: "mac", hostPlatform: "darwin", env: build, target: {}, detectMacSigningSession: () => ({ guiRunner: false }), spawn: () => ({ status: 0, stdout: "0 valid identities found" }) });
  assert.match(unsigned?.[0] ?? "", /no Developer ID Application/, "mac signing is asked at build-app: a release that cannot be signed is refused before the build");
  assert.ok(row("host-signing-win").run({ platform: "win", hostPlatform: "win32", env: build, target: { signingContract: "windows-raw-exe-authenticode-before-nsis-v1" } })?.notRun, "win signing host not asked at build-app");
  const sign = row("host-hardening-blocklist").run({ env: { RK_ADMISSION_STAGE: "sign" }, hardeningBlocklistPath: "/nonexistent/hardening-blocklist.json" });
  assert.ok(Array.isArray(sign), "the sign half still enforces the blocklist");
});

test("an installed signing agent whose runtime differs from this package is named stale; a current one is not", () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "rk-agent-home-"));
  const runtime = path.join(home, "Library", "Application Support", "Orthic Labs", "shared", "signing-agent", "runtime");
  assert.deepEqual(staleSigningAgentFiles({ home }), [], "no agent installed: nothing stale");
  fs.mkdirSync(runtime, { recursive: true });
  for (const name of SIGNING_AGENT_RUNTIME_FILES) fs.copyFileSync(new URL(`./${name}`, import.meta.url), path.join(runtime, name));
  assert.deepEqual(staleSigningAgentFiles({ home }), []);
  fs.appendFileSync(path.join(runtime, "rightkit-signing-agent.mjs"), "\n// 29 November copy\n");
  assert.deepEqual(staleSigningAgentFiles({ home }), ["rightkit-signing-agent.mjs"]);
  fs.rmSync(home, { recursive: true, force: true });
});

test("Mac signing admission names a stale agent before probing it", () => {
  const found = row("host-signing-mac").run({ platform: "mac", hostPlatform: "darwin", env: {}, target: {},
    detectMacSigningSession: () => ({ guiRunner: true }), staleSigningAgentFiles: () => ["rightkit-signing-agent.mjs"],
    probeSigningAgent: () => ({ hasDeveloperId: true, keychainOk: true }) });
  assert.ok(Array.isArray(found) && found.some((m) => /older copies of rightkit-signing-agent\.mjs.*signing-agent install/.test(m)), JSON.stringify(found));
});

// The retired gate.json must never come back into the publish path: every commit since lacks it, so reading it refused
// every publish (rightkit#2435). Nothing in admission or the local publish routes may name it.
test("the release admission and local publish routes never read the retired gate.json", () => {
  for (const file of ["gate-release-admission.mjs", "publish-local-npm.mjs", "publish-local-cargo.mjs"]) {
    const code = fs.readFileSync(new URL(`./${file}`, import.meta.url), "utf8").split("\n").filter((l) => !/^\s*\/\//.test(l)).join("\n");
    assert.doesNotMatch(code, /gate\.json|gateJsonAtCommit|readGateJson/, file);
  }
});
