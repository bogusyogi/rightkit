#!/usr/bin/env node
import { readFileSync } from "node:fs";
import path from "node:path";
import { assertLegalAcceptanceContract, generateNpmLicenseAppendix, syncLegalAcceptanceContract } from "../dist/tooling.js";
import { options } from "./options.mjs";

const USAGE = [
  "rightkit-legal npm-licenses [--root APP] [--product-name NAME] [--output legal/THIRD_PARTY_NPM_LICENSES.html] [--licenses-json FILE]",
  "rightkit-legal contract [--root APP] [--output src/generated/legal-contract.json] [--check]",
].join("\n");

const [command, ...rest] = process.argv.slice(2);

try {
  if (!command || command === "--help") {
    console.log(USAGE);
  } else if (command === "npm-licenses") {
    const args = options(rest, ["--root", "--product-name", "--output", "--licenses-json"], ["--help"]);
    if (args["--help"]) {
      console.log(USAGE);
    } else {
      const result = generateNpmLicenseAppendix({
        appRoot: args.root, productName: args["--product-name"], output: args["--output"],
        groups: args["--licenses-json"] ? JSON.parse(readFileSync(path.resolve(args.root, args["--licenses-json"]), "utf8")) : undefined,
      });
      console.log(`wrote ${result.packageCount} package notices (${result.fallbackCount} installed instances used an SPDX fallback text)`);
    }
  } else if (command === "rust-licenses") {
    throw new Error("rust-licenses is now `right-package notices right-notices.json` (RightKit r2-upload/README.md)");
  } else if (command === "contract") {
    const args = options(rest, ["--root", "--output"], ["--help", "--check"]);
    if (args["--help"]) {
      console.log(USAGE);
    } else {
      const run = args["--check"] ? assertLegalAcceptanceContract : syncLegalAcceptanceContract;
      const contract = run({ contractPath: args["--output"] }, args.root);
      console.log(`${args["--check"] ? "checked" : "wrote"} acceptance contract ${contract.acceptanceVersion}`);
    }
  } else {
    throw new Error(`unknown command: ${command}\n${USAGE}`);
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
