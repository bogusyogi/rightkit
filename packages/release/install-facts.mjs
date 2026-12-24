#!/usr/bin/env node
// The facts `right-release install-channels` renders from, taken from the built installers: each one's
// immutable URL, SHA-256 and size beside the app's identity. Run from the app root:
//   node node_modules/@rightkit/release/install-facts.mjs --identity <file.json> --host https://HOST
//     [--mac X.dmg] [--windows Setup.exe --signer CN=...] [--linux app.tar.gz] [--out DIR] [--approve SHA256]
// The identity file names the app and, for each platform it releases, the object key under the host
// (`{version}` is replaced); that platform's installer must then be given.
import { createHash } from "node:crypto";
import * as nodeFs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { spawnSync } from "./background-process.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";

const USAGE = "usage: install-facts.mjs --identity <file.json> --host https://HOST [--mac <dmg>] [--windows <setup.exe> --signer CN=...] [--linux <tar.gz>] [--out <dir>] [--approve <SHA-256 of install-channels.json>]";

export class InstallFactsError extends Error {
  constructor(message) { super(message); this.name = "InstallFactsError"; this.code = "RK_INSTALL_FACTS"; }
}
const fail = (message) => { throw new InstallFactsError(message); };

export function channelFacts({ identity, version, host, signer, installers, readFile = nodeFs.readFileSync }) {
  if (!version) fail("the release config states no version");
  if (!host) fail("--host is required");
  const at = (template) => template.replaceAll("{version}", version);
  const artifact = (platform) => {
    const file = installers[platform];
    if (!file) fail(`--${platform} is required`);
    const bytes = readFile(file);
    return { url: `${host}/${at(identity[platform].object)}`, sha256: createHash("sha256").update(bytes).digest("hex"), size: bytes.length };
  };
  const facts = {
    app: identity.app,
    productName: identity.productName,
    version,
    publisher: identity.publisher,
    publisherId: identity.publisherId,
    description: identity.description,
    homepage: `${host}/`,
    host,
  };
  if (identity.mac) {
    const { object, ...mac } = identity.mac;
    facts.mac = { ...artifact("mac"), ...mac };
  }
  if (identity.windows) {
    if (!signer) fail("--signer is required");
    const { object, ...windows } = identity.windows;
    facts.windows = { ...artifact("windows"), signerSubject: signer, ...windows };
  }
  if (identity.linux) {
    const { arch = "x86_64", file, object, ...linux } = identity.linux;
    if (installers.linux && file && path.basename(installers.linux) !== at(file)) fail(`--linux must be ${at(file)}`);
    facts.linux = { [arch]: artifact("linux"), ...linux };
  }
  return facts;
}

export async function main(argv, { root = process.cwd(), run = spawnSync } = {}) {
  const text = { type: "string" };
  const { values } = parseArgs({ args: argv, options: { identity: text, host: text, signer: text, mac: text, windows: text, linux: text, out: text, approve: text } });
  if (!values.identity) { console.error(USAGE); return 2; }
  const identity = JSON.parse(nodeFs.readFileSync(values.identity, "utf8"));
  const needed = ["host", ...(identity.windows ? ["signer"] : []), ...["mac", "windows", "linux"].filter((platform) => identity[platform])];
  const missing = needed.find((name) => !values[name]);
  if (missing) {
    console.error(`install-facts: --${missing} is required`);
    console.error(USAGE);
    return 2;
  }
  const config = await importReleaseConfig(path.join(root, defaultReleaseConfigFile(root)), { lenient: true });
  const facts = channelFacts({
    identity,
    version: config?.version,
    host: values.host,
    signer: values.signer,
    installers: { mac: values.mac, windows: values.windows, linux: values.linux },
  });
  const out = values.out ?? path.join(root, "dist", "install-channels");
  nodeFs.mkdirSync(out, { recursive: true });
  const factsFile = path.join(out, "facts.json");
  nodeFs.writeFileSync(factsFile, `${JSON.stringify(facts, null, 2)}\n`);
  // Through the command, so its host and upload rules apply.
  const cli = fileURLToPath(new URL("./cli/right-release.mjs", import.meta.url));
  const result = run(process.execPath,[cli, "install-channels", "--facts", factsFile, "--out", out, ...(values.approve ? ["--approve", values.approve] : [])], { stdio: "inherit" });
  if (result.error) throw result.error;
  return result.status ?? 1;
}

if (invokedDirectly(import.meta.url)) {
  main(process.argv.slice(2)).then(
    (code) => { process.exitCode = code; },
    (error) => { console.error(`install facts: ${error.message}`); process.exitCode = 1; },
  );
}
