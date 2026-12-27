// The Windows signer credential is judged offline: three variables, a PEM with its key, and the certificate's own expiry.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { checkSignerCredential, SIGNER_ENV, WARN_DAYS } from "./signer-credential.mjs";
import { HOST_ROWS } from "./admission-host.mjs";

const DAY = 86_400_000;
function pemExpiring(days) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-signer-"));
  const key = path.join(dir, "k.pem"); const crt = path.join(dir, "c.pem");
  // The openssl on a Windows path may look for its settings on a drive that is not there, so it gets some.
  const settings = path.join(dir, "openssl.cnf");
  fs.writeFileSync(settings, "[req]\ndistinguished_name = name\n[name]\n");
  const gen = spawnSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", crt, "-subj", "/CN=orthic-dell-artifact-signer", "-days", String(Math.max(days, 1))], { encoding: "utf8", env: { ...process.env, OPENSSL_CONF: settings } });
  assert.equal(gen.status, 0, gen.stderr);
  const file = path.join(dir, "signer.pem");
  fs.writeFileSync(file, `${fs.readFileSync(crt, "utf8")}${fs.readFileSync(key, "utf8")}`);
  return { file, done: () => fs.rmSync(dir, { recursive: true, force: true }) };
}
const reader = (vars) => (name) => vars[name] ?? "";
const read = (file) => fs.readFileSync(file, "utf8");

test("missing variables are each named", () => {
  const r = checkSignerCredential({ env: reader({}), exists: () => false, readFile: read });
  assert.equal(r.ok, false);
  for (const name of SIGNER_ENV) assert.ok(r.problems.some((p) => p.startsWith(`${name} is not set`)), name);
});

test("a PEM path that does not exist is named", () => {
  const r = checkSignerCredential({ env: reader({ AZURE_TENANT_ID: "t", AZURE_CLIENT_ID: "c", AZURE_CLIENT_CERTIFICATE_PATH: "C:\\azsign\\dell-signer.pem" }), exists: () => false, readFile: read });
  assert.match(r.problems.join(), /dell-signer\.pem does not exist/);
});

test("a live certificate passes, one inside 30 days warns, an expired one fails with how to renew it", { skip: spawnSync("openssl", ["version"]).status !== 0 && "needs openssl" }, () => {
  const vars = (file) => ({ AZURE_TENANT_ID: "t", AZURE_CLIENT_ID: "c", AZURE_CLIENT_CERTIFICATE_PATH: file });
  const fresh = pemExpiring(400);
  const soon = pemExpiring(10);
  try {
    const ok = checkSignerCredential({ env: reader(vars(fresh.file)), exists: fs.existsSync, readFile: read });
    assert.deepEqual([ok.ok, ok.warnings.length, ok.problems.length], [true, 0, 0]);
    assert.ok(ok.daysLeft >= 395);
    const warn = checkSignerCredential({ env: reader(vars(soon.file)), exists: fs.existsSync, readFile: read });
    assert.equal(warn.ok, true);
    assert.match(warn.warnings[0], /expires on .* renew it/);
    const later = checkSignerCredential({ env: reader(vars(soon.file)), exists: fs.existsSync, readFile: read, now: Date.now() + 20 * DAY });
    assert.equal(later.ok, false);
    assert.match(later.problems[0], /expired on .*az ad app credential reset .*--create-cert --years 2/);
    assert.equal(WARN_DAYS, 30);
  } finally { fresh.done(); soon.done(); }
});

test("a PEM with a certificate and no private key is refused", { skip: spawnSync("openssl", ["version"]).status !== 0 && "needs openssl" }, () => {
  const p = pemExpiring(100);
  try {
    const certOnly = p.file.replace("signer.pem", "cert-only.pem");
    fs.writeFileSync(certOnly, /-----BEGIN CERTIFICATE-----[\s\S]+?-----END CERTIFICATE-----/.exec(fs.readFileSync(p.file, "utf8"))[0]);
    const r = checkSignerCredential({ env: reader({ AZURE_TENANT_ID: "t", AZURE_CLIENT_ID: "c", AZURE_CLIENT_CERTIFICATE_PATH: certOnly }), exists: fs.existsSync, readFile: read });
    assert.match(r.problems.join(), /no private key/);
  } finally { p.done(); }
});

test("admission host-signing-win reads SIGNER_ENV from Windows User registry scope when absent from process.env", { skip: spawnSync("openssl", ["version"]).status !== 0 && "needs openssl" }, () => {
  const fresh = pemExpiring(400);
  const soon = pemExpiring(10);
  try {
    const hostSigningWin = HOST_ROWS.find((r) => r.id === "host-signing-win");
    assert.ok(hostSigningWin, "host-signing-win row exists");
    const makeCtx = (pemFile) => {
      const userRegistry = {
        AZURE_SIGNTOOL_PATH: "C:\\Tools\\signtool.exe",
        AZURE_CODESIGN_DLIB_PATH: "C:\\Tools\\Azure.CodeSigning.Dlib.dll",
        AZURE_ARTIFACT_SIGNING_ENDPOINT: "[https://eus.codesigning.azure.net](https://eus.codesigning.azure.net)",
        AZURE_ARTIFACT_SIGNING_ACCOUNT: "rightapps",
        AZURE_ARTIFACT_SIGNING_PROFILE: "rightapps",
        AZURE_TENANT_ID: "tenant-guid",
        AZURE_CLIENT_ID: "client-guid",
        AZURE_CLIENT_CERTIFICATE_PATH: pemFile,
      };
      return {
        platform: "win",
        hostPlatform: "win32",
        target: { signingContract: "windows-raw-exe-authenticode-before-nsis-v1" },
        env: {},
        exists: (candidate) => candidate === "C:\\Tools\\signtool.exe" || candidate === "C:\\Tools\\Azure.CodeSigning.Dlib.dll" || candidate === pemFile,
        fs: { readFileSync: (file, enc) => fs.readFileSync(file, enc), readdirSync: () => [] },
        spawn: (cmd, args) => {
          assert.equal(cmd, "powershell");
          const script = String(args.at(-1) ?? "");
          const asked = [...script.matchAll(/'([^']+)'/g)].map((m) => m[1]).filter((k) => k !== "User" && k !== "=");
          const stdout = asked.map((k) => k + "=" + (userRegistry[k] ?? "")).join("\r\n");
          return { status: 0, stdout, stderr: "" };
        },
      };
    };
    assert.deepEqual(hostSigningWin.run(makeCtx(fresh.file)), []);
    const warningOutcome = hostSigningWin.run(makeCtx(soon.file));
    assert.deepEqual(warningOutcome.findings, []);
    assert.match(warningOutcome.warn, /expires on .* renew it/);
  } finally {
    fresh.done();
    soon.done();
  }
});
