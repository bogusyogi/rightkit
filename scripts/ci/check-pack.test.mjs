import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import http from "node:http";
import { fromWorkspace, liveVersions, meets, pinnedElsewhere } from "./check-pack.mjs";

const crate = (name, ...dependencies) => ({ id: name, name, version: "1.1.0", dependencies });
const path = (name, req = "^1.1.0") => ({ name, req, path: `/w/crates/${name}` });
const workspace = (...packages) => ({ packages, workspace_members: packages.map((p) => p.id) });
const live = (versions) => async (name) => versions[name] ?? [];
const names = ({ missing, patched }) => [missing.map((p) => p.name), patched.map((p) => p.name)];

test("a sibling a published version satisfies comes from the registry, with everything below it", async () => {
  const metadata = workspace(crate("rightkit-a", path("rightkit-b", "^1.0.0")), crate("rightkit-b", path("rightkit-c")), crate("rightkit-c"));
  assert.deepEqual(names(await fromWorkspace(metadata, "rightkit-a", live({ "rightkit-b": ["1.0.3"] }))), [[], []]);
});

test("a sibling nothing published satisfies is packaged, and all it reaches by path is taken with it", async () => {
  const metadata = workspace(
    crate("rightkit-a", path("rightkit-b"), { name: "serde", req: "^1" }),
    crate("rightkit-b", path("rightkit-c"), path("rightkit-d")),
    crate("rightkit-c", path("rightkit-a")),
    crate("rightkit-d"),
  );
  const published = live({ "rightkit-b": ["1.0.0"], "rightkit-c": ["1.1.0"] });
  assert.deepEqual(names(await fromWorkspace(metadata, "rightkit-a", published)), [["rightkit-b", "rightkit-d"], ["rightkit-b", "rightkit-d", "rightkit-c"]]);
});

test("a path dev-dependency without a version is not in the package", async () => {
  const metadata = workspace(crate("rightkit-a", path("rightkit-b", "*")), crate("rightkit-b"));
  assert.deepEqual(names(await fromWorkspace(metadata, "rightkit-a", live({}))), [[], []]);
});

test("a crate or sibling outside the root workspace is named, not skipped", async () => {
  await assert.rejects(fromWorkspace(workspace(crate("rightkit-a", path("rightkit-mesh-ffi"))), "rightkit-a", live({})), /rightkit-mesh-ffi, which is outside/);
  await assert.rejects(fromWorkspace(workspace(), "rightkit-mesh-ffi", live({})), /not a member/);
});

test("a requirement is met as cargo reads it", () => {
  for (const [version, requirement, met] of [
    ["0.2.1", "^0.2.1", true], ["0.2.9", "^0.2.1", true], ["0.2.0", "^0.2.1", false], ["0.3.0", "^0.2.1", false],
    ["1.4.0", "^1.2.3", true], ["2.0.0", "^1.2.3", false], ["1.2.2", "^1.2.3", false],
    ["0.0.3", "^0.0.3", true], ["0.0.4", "^0.0.3", false], ["0.5.9", "^0.5", true], ["1.9.0", "^1", true],
    ["1.2.3", "=1.2.3", true], ["1.2.4", "=1.2.3", false],
    ["1.1.0", ">=1, <2", true], ["1.5.0", ">=1, <2", false],
  ]) assert.equal(meets(version, requirement, "1.1.0"), met, `${version} ${requirement}`);
});
test("an unknown system is refused by name before anything is packaged", () => {
  const run = spawnSync(process.execPath, [fileURLToPath(new URL("./check-pack.mjs", import.meta.url)), "rightkit-logs", "freebsd"], { encoding: "utf8", env: {} });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /unknown system "freebsd"/);
});

test("with no crate the command refuses with the usage and exit code 1", () => {
  const run = spawnSync(process.execPath, [fileURLToPath(new URL("./check-pack.mjs", import.meta.url))], { encoding: "utf8", env: {} });
  assert.equal(run.status, 1);
  assert.match(run.stderr, /usage: check-pack\.mjs <crate> \[linux\|macos\|windows\]/);
});

test("the crates.io index gives the versions a requirement can pick: not yanked, no pre-release; an absent crate has none; a refusal is named", async () => {
  const lines = (...entries) => entries.map((entry) => JSON.stringify(entry)).join("\n") + "\n";
  const index = {
    "/ri/gh/rightkit-ok": lines({ vers: "1.0.0", yanked: false }, { vers: "1.0.1", yanked: true }, { vers: "1.1.0-rc.1", yanked: false }, { vers: "1.2.0", yanked: false }),
  };
  const server = http.createServer((request, response) => {
    if (request.url === "/ri/gh/rightkit-broken") {
      response.writeHead(500, { "content-type": "text/plain" });
      response.end("upstream trouble");
    } else if (Object.hasOwn(index, request.url)) {
      response.writeHead(200, { "content-type": "text/plain" });
      response.end(index[request.url]);
    } else {
      response.writeHead(404);
      response.end();
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const base = `http://127.0.0.1:${server.address().port}`;
    assert.deepEqual(await liveVersions("rightkit-ok", base), ["1.0.0", "1.2.0"]);
    assert.deepEqual(await liveVersions("rightkit-absent", base), []);
    await assert.rejects(liveVersions("rightkit-broken", base), /the crates\.io index answered HTTP 500 for rightkit-broken/);
  } finally {
    server.close();
    server.closeAllConnections();
  }
});

test("a crate taken from the workspace that the archive's lock file pins at another version is lifted, and nothing else", () => {
  // Made-up names and versions: a real crate's committed version would break this test on its next bump.
  const lock = [["fx-approvals", "7.0.4"], ["fx-fs", "7.1.6"], ["serde", "1.0.0"], ["fx-time", "7.2.1"]]
    .map(([name, version]) => `[[package]]\nname = "${name}"\nversion = "${version}"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n`).join("\n");
  const patched = [{ name: "fx-approvals", version: "7.0.5" }, { name: "fx-fs", version: "7.1.6" }, { name: "fx-db", version: "7.3.14" }];
  assert.deepEqual(pinnedElsewhere(`version = 4\n\n${lock}`, patched), ["fx-approvals@7.0.4"]);
  assert.deepEqual(pinnedElsewhere("version = 4\n", patched), []);
});

test("the command runs the packing of its crate: a crate the workspace does not have stops it with an error", () => {
  const script = fileURLToPath(new URL("./check-pack.mjs", import.meta.url));
  const run = spawnSync(process.execPath, [script, "rightkit-no-such-crate-zz", "linux"], { encoding: "utf8" });
  assert.notEqual(run.status, 0);
  assert.notEqual(run.stderr.trim(), "");
});
