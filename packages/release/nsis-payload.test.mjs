import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { fileURLToPath } from "node:url";
import { inspectNsisContents, nsisInstallersOf, listNsisPayload, parseSevenZipListing, resolveSevenZip, verifyNsisEmbeddedBinary } from "./nsis-payload.mjs";
import { PRIVATE_DEV_ENTRY_MARKER } from "./qa-control-scan.mjs";

const workspace = mkdtempSync(path.join(tmpdir(), "rightkit-nsis-"));
after(() => rmSync(workspace, { recursive: true, force: true }));

// 7-Zip's technical listing: an archive record, a rule, then one record per member.
// The blank `Attributes` and absent timestamps are what the column-aligned listing
// gets wrong, so they are reproduced here deliberately.
const LISTING = [
  "Path = D:\\out\\App_1.2.3_x64-setup.exe",
  "Type = Nsis",
  "",
  "----------",
  "Path = $PLUGINSDIR\\System.dll",
  "Size = 12288",
  "Attributes = ",
  "",
  "Path = app with spaces.exe",
  "Size = 13750736",
  "Attributes = ",
  "",
  "Path = legal",
  "Size = 0",
  "Folder = +",
  "Attributes = D",
  "",
  "Path = legal\\EULA.md",
  "Size = 16723",
  "Attributes = A",
  "",
].join("\n");

function listingFor(...entries) {
  return [
    "Path = D:\\out\\setup.exe",
    "Type = Nsis",
    "",
    "----------",
    ...entries.flatMap((entry) => [
      `Path = ${entry.replace(/\//g, "\\")}`,
      "Size = 123",
      "Attributes = A",
      "",
    ]),
  ].join("\n");
}

test("parses 7-Zip technical listings, including blank dates and spaced names", () => {
  const entries = parseSevenZipListing(LISTING);
  assert.deepEqual(entries.map((entry) => entry.name), [
    "$PLUGINSDIR/System.dll",
    "app with spaces.exe",
    "legal/EULA.md",
  ]);
  assert.equal(entries[1].sizeBytes, 13_750_736);
});

test("ignores the archive's own record above the rule", () => {
  const entries = parseSevenZipListing(LISTING);
  assert.equal(entries.some((entry) => entry.name.endsWith("setup.exe")), false);
});

test("listNsisPayload surfaces the 7-Zip failure instead of reporting an empty payload", () => {
  assert.throws(
    () => listNsisPayload("installer.exe", {
      sevenZip: "7z",
      run: () => ({ status: 2, stdout: "", stderr: "Cannot open the file as archive" }),
    }),
    /could not read the NSIS payload.*Cannot open the file as archive/s,
  );
});

// 7-Zip stands in here: it lists the members and writes them out, as `x` does.
function installerHolding(members, { extracted = members, status = 0 } = {}) {
  return (_command, args) => {
    if (args[0] === "l") return { status: 0, stdout: listingFor(...Object.keys(members)), stderr: "" };
    const destination = args.find((arg) => arg.startsWith("-o")).slice(2);
    for (const [name, bytes] of Object.entries(extracted)) {
      mkdirSync(path.join(destination, path.posix.dirname(name)), { recursive: true });
      writeFileSync(path.join(destination, ...name.split("/")), bytes);
    }
    return { status, stdout: "", stderr: status ? "Unsupported Method" : "" };
  };
}
const inspect = (members, options = {}) => {
  const said = [];
  const result = inspectNsisContents(path.join(workspace, "setup.exe"), { sevenZip: "7z", run: installerHolding(members, options), isSigned: (file) => readFileSync(file, "utf8").startsWith("SIGNED"), log: (line) => said.push(line), ...options });
  return { ...result, said };
};

test("the installer of every Windows contract is opened, also one that is only an artifact", () => {
  const files = ["bundle/nsis/App-setup.exe"];
  for (const signingContract of ["windows-raw-exe-authenticode-before-nsis-v1", "windows-payload-authenticode-before-nsis-v1"]) assert.deepEqual(nsisInstallersOf({ signingContract, sign: { files } }), files);
  const portable = { signingContract: "windows-raw-exe-authenticode-before-portable-v1", artifacts: ["dist/Pulse-Setup-x64.exe", "dist/facts.json"] };
  assert.deepEqual(nsisInstallersOf({ ...portable, packageKind: "nsis" }), ["dist/Pulse-Setup-x64.exe"]);
  assert.deepEqual(nsisInstallersOf(portable), [], "a portable app has no installer to open");
});

test("every member of the installer is looked at: unsigned DLLs are named, NSIS's own files are not asked for a signature", () => {
  const result = inspect({ "app.exe": "SIGNED", "runtime/tool.exe": "SIGNED", "runtime/vendor.dll": "plain", "$PLUGINSDIR/System.dll": "plain", "uninstall.exe": "plain", "legal/EULA.md": "text" });
  assert.equal(result.members, 6);
  assert.deepEqual(result.unsignedDlls, ["runtime/vendor.dll"]);
  assert.match(result.said.join("\n"), /runtime\/vendor\.dll/);
});

test("an unsigned program anywhere in the installer is named in a warning and kept for the evidence", () => {
  const result = inspect({ "app.exe": "SIGNED", "runtime/whisper-cli.exe": "plain", "runtime/b.EXE": "plain" });
  assert.deepEqual(result.unsignedExes, ["runtime/b.EXE", "runtime/whisper-cli.exe"]);
  assert.match(result.said.join("\n"), /WARNING.*runtime\/b\.EXE, runtime\/whisper-cli\.exe/);
});

test("a member that carries the private dev entry is refused, whatever it is called", () => {
  assert.throws(() => inspect({ "app.exe": "SIGNED", "resources/helper.bin": `x${PRIVATE_DEV_ENTRY_MARKER}x` }), /private dev entry point[\s\S]*helper\.bin/);
});

test("an installer that cannot be listed or wholly extracted is refused, never passed", () => {
  assert.throws(() => inspect({ "app.exe": "SIGNED" }, { status: 2 }), /could not extract every member.*Unsupported Method/);
  assert.throws(() => inspect({ "app.exe": "SIGNED", "data.bin": "x" }, { extracted: { "app.exe": "SIGNED" } }), /lists 2 and 1 came out/);
  assert.throws(() => inspect({}), /lists no member/);
});

test("verifyNsisEmbeddedBinary accepts a payload whose bytes match the signed EXE", () => {
  const installer = path.join(workspace, "setup.exe");
  writeFileSync(installer, "installer-container");
  const payload = Buffer.from("signed-executable-bytes");
  const sha256 = createHash("sha256").update(payload).digest("hex");

  const receipt = verifyNsisEmbeddedBinary({
    installer,
    entryName: "app.exe",
    expectedSha256: sha256,
    sevenZip: "7z",
    run: (_command, args) => {
      if (args[0] === "l") return { status: 0, stdout: listingFor("$PLUGINSDIR/release/app.exe"), stderr: "" };
      const destination = args.find((arg) => arg.startsWith("-o")).slice(2);
      assert.equal(args[0], "e");
      assert.equal(args.at(-1), "$PLUGINSDIR/release/app.exe");
      writeFileSync(path.join(destination, "app.exe"), payload);
      return { status: 0, stdout: "Everything is Ok", stderr: "" };
    },
  });

  assert.equal(receipt.sha256, sha256);
  assert.equal(receipt.entry, "app.exe");
  assert.equal(receipt.sizeBytes, payload.length);
  assert.equal(receipt.installerSha256, createHash("sha256").update(readFileSync(installer)).digest("hex"));
});

test("verifyNsisEmbeddedBinary rejects a payload that drifted from the signed EXE", () => {
  const installer = path.join(workspace, "setup-drifted.exe");
  writeFileSync(installer, "installer-container");
  assert.throws(
    () => verifyNsisEmbeddedBinary({
      installer,
      entryName: "app.exe",
      expectedSha256: createHash("sha256").update("signed-executable-bytes").digest("hex"),
      sevenZip: "7z",
      run: (_command, args) => {
        if (args[0] === "l") return { status: 0, stdout: listingFor("$PLUGINSDIR/release/app.exe"), stderr: "" };
        const destination = args.find((arg) => arg.startsWith("-o")).slice(2);
        writeFileSync(path.join(destination, "app.exe"), "rewritten-after-signing");
        return { status: 0, stdout: "Everything is Ok", stderr: "" };
      },
    }),
    /does not embed the signed app\.exe.*Authenticode signature is invalid/s,
  );
});

test("verifyNsisEmbeddedBinary fails when the entry is absent rather than passing vacuously", () => {
  const installer = path.join(workspace, "setup-missing.exe");
  writeFileSync(installer, "installer-container");
  assert.throws(
    () => verifyNsisEmbeddedBinary({
      installer,
      entryName: "app.exe",
      expectedSha256: "a".repeat(64),
      sevenZip: "7z",
      run: () => ({ status: 0, stdout: listingFor("other.exe"), stderr: "" }),
    }),
    /could not extract app\.exe/,
  );
});

test("verifyNsisEmbeddedBinary rejects ambiguous payload basenames", () => {
  const installer = path.join(workspace, "setup-ambiguous.exe");
  writeFileSync(installer, "installer-container");
  assert.throws(
    () => verifyNsisEmbeddedBinary({
      installer,
      entryName: "app.exe",
      expectedSha256: "a".repeat(64),
      sevenZip: "7z",
      run: () => ({ status: 0, stdout: listingFor("one/app.exe", "two/app.exe"), stderr: "" }),
    }),
    /could not uniquely identify app\.exe.*found 2 payload entries/s,
  );
});

test("verifyNsisEmbeddedBinary refuses a caller that has no digest to compare against", () => {
  assert.throws(
    () => verifyNsisEmbeddedBinary({ installer: "setup.exe", entryName: "app.exe", expectedSha256: undefined, sevenZip: "7z", run: () => ({ status: 0 }) }),
    /expected a sha256 digest/,
  );
});

test("resolveSevenZip names the fix when 7-Zip is absent", () => {
  assert.throws(
    () => resolveSevenZip({ env: {}, exists: () => false, which: () => null }),
    /install 7-Zip.*RIGHT_RELEASE_SEVENZIP/s,
  );
});

test("resolveSevenZip honours an explicit override and rejects a bad one", () => {
  assert.equal(resolveSevenZip({ env: { RIGHT_RELEASE_SEVENZIP: "C:\\tools\\7z.exe" }, exists: () => true }), "C:\\tools\\7z.exe");
  assert.throws(() => resolveSevenZip({ env: { RIGHT_RELEASE_SEVENZIP: "C:\\gone\\7z.exe" }, exists: () => false }), /does not exist/);
});

test("an exact member is found in the install root the template stages into, and nowhere else", () => {
  const installer = path.join(workspace, "setup-staged.exe");
  writeFileSync(installer, "installer-container");
  const verify = (...members) => verifyNsisEmbeddedBinary({
    installer,
    entryName: "engine.exe",
    expectedSha256: "a".repeat(64),
    exactMember: true,
    sevenZip: "7z",
    run: () => ({ status: 0, stdout: listingFor(...members), stderr: "" }),
  });
  assert.throws(() => verify("resources/engine.exe"), /no such payload entry/);
  assert.throws(() => verify("$INSTDIR.new/resources/engine.exe"), /no such payload entry/);
  assert.throws(() => verify("$TEMP/engine.exe"), /no such payload entry/);
  assert.throws(() => verify("engine.exe", "$INSTDIR.new/engine.exe"), /found 2 payload entries/);
  assert.throws(() => verify("$INSTDIR.new/engine.exe", "$INSTDIR.new/engine.exe"), /found 2 payload entries/);
});

const makensis = [process.env.RK_MAKENSIS, process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, "tauri", "NSIS", "makensis.exe"), "C:\\Program Files (x86)\\NSIS\\makensis.exe", "C:\\Program Files\\NSIS\\makensis.exe"].find((file) => file && existsSync(file));
let sevenZip;
try { sevenZip = resolveSevenZip(); } catch { sevenZip = null; }
const skip = (process.platform !== "win32" && "not run: makensis payload names are a Windows matter") || (!makensis && "not run: no makensis.exe (set RK_MAKENSIS)") || (!sevenZip && "not run: no 7-Zip");

test("a real installer built from the template's staging lines yields its externalBin and identity file", { skip }, () => {
  const dir = mkdtempSync(path.join(workspace, "real-"));
  const files = Object.fromEntries(["demo.exe", "engine.exe", "identity.msix"].map((name) => {
    const file = path.join(dir, name);
    writeFileSync(file, `bytes of ${name}`);
    return [name, file];
  }));
  const template = readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8").replaceAll("\r\n", "\n");
  const staging = template.slice(template.indexOf("; Copy main executable"), template.indexOf("; Create uninstaller"));
  const each = (text, list, items) => text.replace(new RegExp(`\\{\\{#each ${list}\\}\\}([\\s\\S]*?)\\{\\{/each\\}\\}`), (_, body) =>
    items.map(([key, value]) => body.replaceAll("{{no-escape @key}}", () => key).replaceAll("{{this.[1]}}", value).replaceAll("{{this}}", value)).join(""));
  const rendered = each(each(each(staging, "resources_dirs", []), "resources", [[files["identity.msix"], "identity.msix"]]), "binaries", [[files["engine.exe"], "engine.exe"]]);
  assert.ok(rendered.includes("engine.exe") && !rendered.includes("{{"), rendered);
  const installer = path.join(dir, "setup.exe");
  const script = path.join(dir, "setup.nsi");
  writeFileSync(script, `\uFEFF${[
    "Unicode true", "RequestExecutionLevel user", `!include "${fileURLToPath(new URL("./templates/nsis-app-hooks.nsh", import.meta.url))}"`,
    `!define MAINBINARYSRCPATH "${files["demo.exe"]}"`, `OutFile "${installer}"`, 'Name "Demo"',
    "Section", "!insertmacro RK_STAGE_BEGIN", rendered, "SectionEnd", "",
  ].join("\n")}`);
  const made = spawnSync(makensis, ["/V2", script], { encoding: "utf8" });
  assert.equal(made.status, 0, `${made.stdout}\n${made.stderr}`);
  assert.ok(listNsisPayload(installer).some((member) => member.name === "$INSTDIR.new/engine.exe"), JSON.stringify(listNsisPayload(installer)));
  for (const name of ["engine.exe", "identity.msix"]) {
    const sha256 = createHash("sha256").update(readFileSync(files[name])).digest("hex");
    assert.equal(verifyNsisEmbeddedBinary({ installer, entryName: name, expectedSha256: sha256, exactMember: true }).sha256, sha256);
  }
});

test("an installer whose uninstaller this release did not sign is refused", () => {
  const unsigned = () => { throw new Error("No signature found"); };
  const members = { "app.exe": "SIGNED", "uninstall.exe": "plain" };
  assert.throws(() => inspect(members, { checkUninstaller: unsigned }), /uninstaller it installs is not signed.*No signature found.*rk-sign-uninstaller/s);
  assert.equal(inspect(members, { checkUninstaller: () => {} }).members, 2);
  assert.throws(() => inspect({ "app.exe": "SIGNED" }, { checkUninstaller: () => {}, requireUninstaller: true }), /holds no uninstall\.exe/);
});
