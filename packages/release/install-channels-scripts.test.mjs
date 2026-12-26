import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { renderInstallPs1, renderInstallSh } from "./install-channels.mjs";

const artifact = (name) => ({ url: `https://files.example.test/editor/versions/1.2.3/${name}`, sha256: "a".repeat(64), size: 3 });
const facts = {
  app: "editor", productName: "Editor", version: "1.2.3", publisher: "O'Brien", description: "A text editor",
  homepage: "https://example.test/", host: "https://example.test",
  windows: { ...artifact("Editor-setup.exe"), signerSubject: "CN=O'Brien", installDirectory: "%LOCALAPPDATA%\\Editor", exe: "editor.exe" },
  linux: { x86_64: artifact("editor.tar.gz"), binary: "editor" },
};

test("install.ps1 quotes an apostrophe and stops only this install's processes", { skip: process.platform !== "win32" }, () => {
  const script = renderInstallPs1(facts);
  const line = (start) => script.split("\n").find((text) => text.trim().startsWith(start)).trim();
  const probe = [
    "$Dest = 'C:\\x\\Editor'",
    line("$Signer ="),
    "function Get-Process { [pscustomobject]@{ Path = 'C:\\x\\Editor\\editor.exe' }; [pscustomobject]@{ Path = 'C:\\x\\Editor Beta\\editor.exe' } }",
    "function Stop-Process { param([switch]$Force) process { $_.Path } }",
    line("$prefix ="),
    line("Get-Process"),
    "$Signer",
  ].join("\n");
  const run = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", probe], { encoding: "utf8", windowsHide: true });
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(run.stdout.trim().split(/\r?\n/), ["C:\\x\\Editor\\editor.exe", "CN=O'Brien"]);
});

test("install.sh upgrades and uninstalls without touching the app's data beside it", { skip: process.platform === "win32" }, (t) => {
  const root = mkdtempSync(path.join(tmpdir(), "rk-install-sh-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const [bin, home, payload] = ["bin", "home", "payload"].map((name) => path.join(root, name));
  for (const dir of [bin, home, payload]) mkdirSync(dir);
  writeFileSync(path.join(payload, "editor"), "#!/bin/sh\n", { mode: 0o755 });
  const archive = path.join(root, "editor.tar.gz");
  assert.equal(spawnSync("tar", ["-czf", archive, "-C", payload, "editor"]).status, 0);
  // Stand-ins for the network, the system name and the digest; the rest of the script runs as written.
  const stubs = {
    curl: 'while [ "$1" != "-o" ]; do shift; done; cp "$ARCHIVE" "$2"',
    uname: '[ "$1" = "-s" ] && echo Linux || echo x86_64',
    shasum: `echo "${"a".repeat(64)}  x"`,
  };
  for (const [name, body] of Object.entries(stubs)) { writeFileSync(path.join(bin, name), `#!/bin/sh\n${body}\n`); chmodSync(path.join(bin, name), 0o755); }
  const script = path.join(root, "install.sh");
  writeFileSync(script, renderInstallSh(facts));
  const env = { PATH: `${bin}:${process.env.PATH}`, HOME: home, ARCHIVE: archive };
  const run = (...args) => spawnSync("sh", [script, ...args], { env, encoding: "utf8" });
  const share = path.join(home, ".local", "share", "editor");
  const data = path.join(share, "documents.db");
  mkdirSync(share, { recursive: true });
  writeFileSync(data, "kept");
  // As an earlier script left it: the program straight in the share folder.
  writeFileSync(path.join(share, "editor"), "old", { mode: 0o755 });
  for (const pass of [1, 2]) {
    const result = run();
    assert.equal(result.status, 0, `install ${pass}: ${result.stderr}`);
    assert.ok(existsSync(data) && existsSync(path.join(home, ".local", "bin", "editor")));
    assert.ok(lstatSync(path.join(share, "editor")).isSymbolicLink(), "what named the old path still starts the program");
  }
  const removed = run("--uninstall");
  assert.equal(removed.status, 0, removed.stderr);
  assert.ok(existsSync(data) && !existsSync(path.join(share, "rightkit-app")));
  assert.throws(() => lstatSync(path.join(share, "editor")), "the link goes with the program");
});
