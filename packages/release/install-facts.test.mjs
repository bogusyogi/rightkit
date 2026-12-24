import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { channelFacts, main } from "./install-facts.mjs";
import { validateChannelFacts } from "./install-channels.mjs";

const identity = Object.freeze({
  app: "tool",
  productName: "Tool",
  publisher: "Vendor",
  publisherId: "Vendor",
  description: "Tool",
  mac: { object: "tool/mac/{version}/Tool.dmg", teamId: "ABCDE12345", bundleId: "com.example.tool", appName: "Tool.app" },
  windows: { object: "tool/windows/{version}/Setup.exe", installDirectory: "%LOCALAPPDATA%\\Programs\\Tool", exe: "Tool.exe" },
  linux: { file: "tool-{version}-linux-x86_64.tar.gz", object: "tool/linux/{version}/tool-{version}-linux-x86_64.tar.gz", binary: "tool", installer: "install.sh" },
});
const installers = { mac: "out/Tool.dmg", windows: "out/Setup.exe", linux: "out/tool-1.2.3-linux-x86_64.tar.gz" };
const input = { identity, version: "1.2.3", host: "https://downloads.example.com", signer: "CN=Vendor", installers, readFile: (file) => Buffer.from(file) };

test("each installer is named by its immutable URL, digest and size", () => {
  const facts = channelFacts(input);
  assert.deepEqual(facts.linux.x86_64, {
    url: "https://downloads.example.com/tool/linux/1.2.3/tool-1.2.3-linux-x86_64.tar.gz",
    sha256: createHash("sha256").update(installers.linux).digest("hex"),
    size: installers.linux.length,
  });
  assert.equal(facts.mac.url, "https://downloads.example.com/tool/mac/1.2.3/Tool.dmg");
  assert.equal(facts.mac.object, undefined);
  assert.deepEqual(facts.windows, {
    url: "https://downloads.example.com/tool/windows/1.2.3/Setup.exe",
    sha256: createHash("sha256").update(installers.windows).digest("hex"),
    size: installers.windows.length,
    signerSubject: "CN=Vendor",
    installDirectory: "%LOCALAPPDATA%\\Programs\\Tool",
    exe: "Tool.exe",
  });
  assert.equal(facts.homepage, "https://downloads.example.com/");
  assert.doesNotThrow(() => validateChannelFacts(facts));
});

test("a declared platform needs its installer, the signer and the versioned Linux name", () => {
  assert.throws(() => channelFacts({ ...input, installers: { ...installers, mac: undefined } }), /--mac is required/);
  assert.throws(() => channelFacts({ ...input, signer: undefined }), /--signer is required/);
  assert.throws(() => channelFacts({ ...input, installers: { ...installers, linux: "out/tool-1.2.2-linux-x86_64.tar.gz" } }), /--linux must be tool-1\.2\.3/);
  assert.throws(() => channelFacts({ ...input, version: undefined }), /no version/);
  assert.throws(() => channelFacts({ ...input, host: undefined }), /--host is required/);
});

// An app folder with a release config, the identity file and one built installer per platform.
function app(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-facts-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const write = (name, text) => { const file = path.join(root, name); fs.writeFileSync(file, text); return file; };
  write("right-release.config.mjs", 'export default { version: "4.5.6" };\n');
  const flags = {
    identity: write("identity.json", JSON.stringify(identity)),
    host: "https://downloads.example.com",
    signer: "CN=Vendor",
    mac: write("Tool.dmg", "mac"),
    windows: write("Setup.exe", "windows"),
    linux: write("tool-4.5.6-linux-x86_64.tar.gz", "linux"),
    out: path.join(root, "out"),
  };
  const argv = (without) => Object.entries(flags).filter(([name]) => name !== without).flatMap(([name, value]) => [`--${name}`, value]);
  return { root, out: flags.out, argv };
}

test("the command exits 2 with usage when the host, the signer or an installer is missing", (t) => {
  const { root, out, argv } = app(t);
  const script = fileURLToPath(new URL("./install-facts.mjs", import.meta.url));
  for (const name of ["host", "signer", "mac", "windows", "linux"]) {
    const result = spawnSync(process.execPath, [script, ...argv(name)], { cwd: root, encoding: "utf8" });
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, new RegExp(`^install-facts: --${name} is required\\r?\\nusage: install-facts\\.mjs --identity `));
  }
  assert.equal(fs.existsSync(out), false);
});

test("the command takes the config's version, passes --approve on and returns the exit status", async (t) => {
  const { root, out, argv } = app(t);
  const approve = "a".repeat(64);
  const calls = [];
  const run = (command, args) => { calls.push({ command, args }); return { status: 3 }; };
  assert.equal(await main([...argv(), "--approve", approve], { root, run }), 3);
  const factsFile = path.join(out, "facts.json");
  assert.equal(JSON.parse(fs.readFileSync(factsFile, "utf8")).version, "4.5.6");
  assert.equal(calls.length, 1);
  assert.equal(calls[0].command, process.execPath);
  assert.equal(calls[0].args[0], fileURLToPath(new URL("./cli/right-release.mjs", import.meta.url)));
  assert.deepEqual(calls[0].args.slice(1), ["install-channels", "--facts", factsFile, "--out", out, "--approve", approve]);
});
