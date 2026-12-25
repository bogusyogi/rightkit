#!/usr/bin/env node
// Checks what a macOS app bundle carries, from config `macBundleChecks` { appName, arch, files, directories, absent }:
//   right-release mac-bundle-verify --app <bundle.app>           contents (after the build, before signing)
//   right-release mac-bundle-verify --updater <name.app.tar.gz>  the updater archive: the same contents, plus its code
//     signature, stapled ticket, Gatekeeper answer and minisign signature against the shipped updater key.
// Every Mach-O file must carry the declared architecture, and a bundle with none is refused.
import { execFileSync } from "node:child_process";
import { accessSync, constants, existsSync, lstatSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { doorRefusal } from "./door.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { CommandSpecError, loadAppConfig, relativeInside } from "./command-spec.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";

const fail = (message) => { throw new CommandSpecError(message); };
const capture = (cmd, args, env = {}) => execFileSync(cmd, args, { windowsHide: true, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, ...env } });

function walk(directory) {
  return readdirSync(directory).flatMap((entry) => {
    const absolute = path.join(directory, entry);
    const stat = lstatSync(absolute);
    return stat.isDirectory() ? walk(absolute) : stat.isFile() ? [absolute] : [];
  });
}

function checks(config) {
  const declared = config?.macBundleChecks;
  if (!declared || typeof declared.arch !== "string" || !declared.arch) fail("macBundleChecks.arch must name the required architecture");
  const list = (key) => (declared[key] ?? []).map((value) => relativeInside(value, `macBundleChecks.${key}`));
  return { appName: declared.appName, arch: declared.arch, files: list("files"), directories: list("directories"), absent: list("absent") };
}

export function verifyBundleContents({ app, config, run = capture }) {
  const { arch, files, directories, absent } = checks(config);
  if (!existsSync(app)) fail(`no app bundle at ${app}`);
  const at = (value) => statSync(path.join(app, value), { throwIfNoEntry: false });
  for (const value of files) if (!at(value)?.isFile()) fail(`the app has no file ${value}`);
  for (const value of directories) if (!at(value)?.isDirectory()) fail(`the app has no folder ${value}`);
  for (const value of absent) if (existsSync(path.join(app, value))) fail(`the app must not carry ${value}`);
  let machO = 0;
  for (const file of walk(app)) {
    if (!run("file", ["-b", file]).includes("Mach-O")) continue;
    machO += 1;
    if (!run("lipo", ["-archs", file]).trim().split(/\s+/).includes(arch)) fail(`${path.relative(app, file)} is missing ${arch}`);
  }
  if (machO === 0) fail("the app contains no Mach-O files");
  return machO;
}

export function verifyUpdaterArchive({ appRoot, updater, config, run = capture }) {
  const { appName } = checks(config);
  if (typeof appName !== "string" || !appName.endsWith(".app") || appName !== path.basename(appName)) fail("macBundleChecks.appName must be the bundle's file name (<Name>.app)");
  const archive = path.resolve(appRoot, updater);
  const signature = `${archive}.sig`;
  for (const file of [archive, signature]) {
    accessSync(file, constants.R_OK);
    if (!statSync(file).isFile() || statSync(file).size === 0) fail(`empty release artifact: ${file}`);
  }
  const temp = mkdtempSync(path.join(os.tmpdir(), "rightkit-mac-bundle-verify-"));
  try {
    run("tar", ["-xzf", archive, "-C", temp], { COPYFILE_DISABLE: "1" });
    const app = path.join(temp, appName);
    if (!existsSync(app)) fail(`updater archive does not contain ${appName}`);
    run("codesign", ["--verify", "--deep", "--strict", "--verbose=2", app]);
    run("xcrun", ["stapler", "validate", app]);
    run("spctl", ["--assess", "--type", "execute", "--verbose=4", app]);
    const machO = verifyBundleContents({ app, config, run });
    const tauri = JSON.parse(readFileSync(path.join(appRoot, config.legal?.tauriConfig ?? "src-tauri/tauri.conf.json"), "utf8"));
    const publicKey = Buffer.from(tauri.plugins?.updater?.pubkey ?? "", "base64").toString("utf8");
    if (!publicKey.includes("minisign public key")) fail("invalid Tauri updater public key");
    const publicKeyFile = path.join(temp, "updater.pub");
    writeFileSync(publicKeyFile, publicKey, { mode: 0o600 });
    const encoded = readFileSync(signature, "utf8").replace(/\s+/g, "");
    if (!/^[A-Za-z0-9+/]+={0,2}$/.test(encoded)) fail("invalid base64 Tauri updater signature");
    const signatureFile = path.join(temp, "updater.minisig");
    writeFileSync(signatureFile, Buffer.from(encoded, "base64"), { mode: 0o600 });
    run("minisign", ["-Vm", archive, "-x", signatureFile, "-p", publicKeyFile]);
    return machO;
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

export async function main(argv = process.argv.slice(2), { platform = process.platform, doorRefusal: refuse = doorRefusal } = {}) {
  const flags = { config: defaultReleaseConfigFile() };
  for (let i = 0; i < argv.length; i += 2) {
    if (!["--app", "--updater", "--config"].includes(argv[i]) || !argv[i + 1]) fail(`unknown mac-bundle-verify argument: ${argv[i]}`);
    flags[argv[i].slice(2)] = argv[i + 1];
  }
  if (!flags.app === !flags.updater) fail("give exactly one of --app <bundle> or --updater <archive>");
  if (platform !== "darwin") fail("macOS bundle verification must run on macOS");
  const { config, appRoot } = await loadAppConfig(flags.config);
  const refusal = refuse({ cwd: appRoot, command: "right-release mac-bundle-verify" });
  if (refusal) fail(refusal);
  const count = flags.app
    ? verifyBundleContents({ app: path.resolve(appRoot, flags.app), config })
    : verifyUpdaterArchive({ appRoot, updater: flags.updater, config });
  console.log(`macOS bundle verification passed: ${count} Mach-O files${flags.updater ? ", updater trust and signature" : ""}`);
  return 0;
}

if (invokedDirectly(import.meta.url)) {
  main().then((code) => { process.exitCode = code; }, (error) => {
    console.error(`right-release mac-bundle-verify: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
}
