#!/usr/bin/env node
// The plain-text notice of the components an app bundles (`right-release license-notices text`, config
// `legal.textNotices`): the component list is app data (a JSON manifest), each licence and notice text a file the
// app vendors. A listed text that is missing fails the run; a component with no `license_file` is printed as
// unresolved, and fails only with --strict.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { invokedDirectly } from "./invoked-directly.mjs";
import { CommandSpecError, loadAppConfig, relativeInside } from "./command-spec.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";

const KEYS = ["manifest", "licensesDir", "output", "productName"];
const fail = (message) => { throw new CommandSpecError(message); };
const vendored = (file) => readFileSync(file, "utf8").replace(/^\uFEFF/, "").replace(/\s*$/, "");

export function generateTextNotices({ appRoot, config }) {
  const declared = config?.legal?.textNotices;
  if (!declared || typeof declared !== "object" || Array.isArray(declared)) fail("legal.textNotices must be an object");
  const unknown = Object.keys(declared).filter((key) => !KEYS.includes(key));
  if (unknown.length) fail(`legal.textNotices has unknown key(s): ${unknown.join(", ")} (allowed: ${KEYS.join(", ")})`);
  const manifestFile = relativeInside(declared.manifest, "legal.textNotices.manifest");
  const licensesDir = relativeInside(declared.licensesDir, "legal.textNotices.licensesDir");
  const output = relativeInside(declared.output, "legal.textNotices.output");
  const productName = declared.productName;
  if (typeof productName !== "string" || !productName.trim()) fail("legal.textNotices.productName must be a non-empty string");

  const components = JSON.parse(readFileSync(path.join(appRoot, manifestFile), "utf8")).components ?? [];
  if (components.length === 0) fail(`${manifestFile} has no components`);

  const missing = [];
  const unresolved = [];
  const rule = "=".repeat(78);
  let body = "";
  body += `${rule}\n`;
  body += `${productName} — Third-Party Software Licenses\n`;
  body += `${rule}\n\n`;
  body += `${productName} bundles the third-party components listed below. Each is the\n`;
  body += "property of its respective authors and is distributed under its own license,\n";
  body += "reproduced in full in this file. This notice is provided to satisfy the\n";
  body += "attribution and license-conveyance requirements of those licenses (in\n";
  body += "particular the LGPL, which requires that its full text accompany the\n";
  body += "distribution of the covered component).\n\n";

  const toc = components.map((c, i) => `  ${String(i + 1).padStart(2, "0")}. ${c.name} — ${c.license_id}`).join("\n");
  body += `Contents:\n${toc}\n\n`;

  for (const [i, c] of components.entries()) {
    body += `${rule}\n`;
    body += `${String(i + 1).padStart(2, "0")}. ${c.name}\n`;
    body += `${rule}\n`;
    body += `Role:      ${c.role ?? "(unspecified)"}\n`;
    body += `Platforms: ${(c.platforms ?? []).join(", ") || "(unspecified)"}\n`;
    body += `Source:    ${c.version_source ?? "(unspecified)"}\n`;
    body += `License:   ${c.license_id}\n`;
    if (c.notes) body += `Notes:     ${c.notes}\n`;
    body += "\n";

    if (!c.license_file) {
      unresolved.push(c.name);
      body += ">>> LICENSE TEXT NOT YET VENDORED (UNRESOLVED) <<<\n";
      body += ">>> This component is bundled but its exact license text has not been\n";
      body += ">>> confirmed and vendored. It MUST be resolved before public release.\n\n";
      continue;
    }
    const license = path.join(appRoot, licensesDir, c.license_file);
    if (!existsSync(license)) {
      missing.push(`${c.name} -> ${licensesDir}/${c.license_file}`);
      continue;
    }
    body += `${vendored(license)}\n\n`;
    for (const notice of c.notice_files ?? []) {
      const file = path.join(appRoot, licensesDir, notice);
      if (!existsSync(file)) {
        missing.push(`${c.name} -> ${licensesDir}/${notice}`);
        continue;
      }
      body += `${"-".repeat(78)}\nNotices (${notice})\n${"-".repeat(78)}\n`;
      body += `${vendored(file)}\n\n`;
    }
  }
  // Nothing is written without every listed text: a partial notice must not be staged by a later step.
  if (missing.length) fail(`licence files are missing:\n  ${missing.join("\n  ")}`);
  const target = path.join(appRoot, output);
  writeFileSync(target, body, "utf8");
  return { target, componentCount: components.length, unresolved };
}

export async function main(argv = process.argv.slice(2)) {
  let configFile = defaultReleaseConfigFile();
  let strict = false;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "--strict") strict = true;
    else if (argv[i] === "--config" && argv[i + 1]) configFile = argv[++i];
    else fail(`unknown license-notices text argument: ${argv[i]}`);
  }
  const { config, appRoot } = await loadAppConfig(configFile);
  const { target, componentCount, unresolved } = generateTextNotices({ appRoot, config });
  console.log(`wrote ${target} (${componentCount} components, ${unresolved.length} unresolved)`);
  if (unresolved.length) console.warn(`UNRESOLVED (resolve before public release): ${unresolved.join(", ")}`);
  if (strict && unresolved.length) fail("--strict: refusing to pass with UNRESOLVED components");
  return 0;
}

if (invokedDirectly(import.meta.url)) {
  main().then((code) => { process.exitCode = code; }, (error) => {
    console.error(`right-release license-notices: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
}
