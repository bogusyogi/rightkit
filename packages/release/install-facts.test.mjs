import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { channelFacts } from "./install-facts.mjs";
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
  assert.equal(facts.windows.signerSubject, "CN=Vendor");
  assert.equal(facts.homepage, "https://downloads.example.com/");
  assert.doesNotThrow(() => validateChannelFacts(facts));
});

test("a declared platform needs its installer, the signer and the versioned Linux name", () => {
  assert.throws(() => channelFacts({ ...input, installers: { ...installers, mac: undefined } }), /--mac is required/);
  assert.throws(() => channelFacts({ ...input, signer: undefined }), /--signer is required/);
  assert.throws(() => channelFacts({ ...input, installers: { ...installers, linux: "out/tool-1.2.2-linux-x86_64.tar.gz" } }), /--linux must be tool-1\.2\.3/);
  assert.throws(() => channelFacts({ ...input, version: undefined }), /no version/);
});
