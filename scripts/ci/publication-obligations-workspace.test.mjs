import test from "node:test";
import assert from "node:assert/strict";
import { derivePublicationObligations } from "./publication-obligations.mjs";
import { requiredShardCommands } from "./shards.mjs";

const commandsFor = (name, workspace) => derivePublicationObligations({
  registry: "crates", units: [name], host: "windows",
  memberManifests: [{ dir: `crates/${name}`, text: `[package]\nname = "${name}"\nversion = "1.0.0"\n${workspace}` }],
  crateLocks: { [`crates/${name}`]: `[[package]]\nname = "${name}"\nversion = "1.0.0"\n` },
}).commands.map((row) => row.command);

test("a candidate cannot shorten its own checks by declaring [workspace] on a crate the verifier knows", () => {
  const commands = commandsFor("rightkit-fs", "[workspace]\n");
  assert.ok(commands.includes("gate build . --workspace rightkit-fs"), commands.join("\n"));
});

test("a crate only the candidate has still owes build, clippy and tests", () => {
  assert.ok(commandsFor("only-in-candidate", "").includes("gate build . --workspace only-in-candidate"));
  const own = commandsFor("only-in-candidate", "[workspace]\n");
  for (const verb of ["build", "clippy", "test"]) assert.ok(own.some((command) => command.startsWith(`cargo ${verb} `)), `${verb}: ${own.join("\n")}`);
});

test("a crate with no candidate manifest is refused", () => {
  assert.throws(() => requiredShardCommands("rust:rightkit-fs", { crateManifests: new Map() }), /no candidate manifest for crates\/rightkit-fs/);
});
