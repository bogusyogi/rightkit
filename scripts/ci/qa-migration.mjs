// Compare selected Git objects. A move to a new path, alias, feature, script or
// dependency group is a new consumer. There is no editable exemption list.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { loadTomlParse } from "./toml-parser.mjs";

import retired from "./retired-qa.json" with { type: "json" };

const retiredRust = new Set(retired.legacyCrates);
if (!/^[a-z]+(?:-[a-z]+)+$/.test(retired.ownerPassCommand)) throw new Error("Invalid retired command name");
const source = /\.(?:[cm]?[jt]sx?|rs|go|swift|sh|ps1|cmd|ya?ml|py|toml)$/i;
const executable = new RegExp(String.raw`(?:^|[^\w-])(?:rightkit-qa(?:-journeys)?|${retired.ownerPassCommand}|qa-native|--credential-owner|approve-runner)(?![\w-])|@rightkit\/qa(?![\w-])|\brightkit_(?:qa|control)::`, "g");
// Compare the operation too. Keeping only the executable name would let
// an existing check or help command turn into a retired run at the same key.
const retiredInvocation = /\brightkit-qa(?:\.exe|\.cmd)?["']?\s+(?:["']?journeys["']?\s+["']?run|["']?run-tests)(?![\w-])/gi;
const manifests = new Set(["Cargo.toml", "Cargo.lock", "package.json", ".gate.toml", "journeys.toml", "rightkit-qa.toml"]);

// Skip whole comment lines only. In particular, quoted arguments and inline
// comments stay visible to the route check, even when they contain markers.
function sourceLines(file, text) {
  const slash = /\.(?:[cm]?[jt]sx?|rs|go|swift)$/i.test(file);
  const hash = /\.(?:sh|ps1|ya?ml|py)$/i.test(file);
  if (!slash && !hash) return text;
  return text.split(/\r?\n/).filter(line =>
    !(slash ? /^\s*\/\// : /^\s*#/).test(line)
  ).join("\n");
}

function routes(file, text) {
  const name = path.posix.basename(file);
  const found = [];
  // The service and the private host exercise their own transport. Treat
  // only these owners' Rust calls and direct manifests as internal use.
  // Other legacy commands, packages and nested examples remain forbidden.
  const controlSource = /^crates\/(?:rightkit-control|rightkit-qa-host)\/(?:src|tests)\/.+\.rs$/.test(file);
  const controlManifest = /^crates\/(?:rightkit-control|rightkit-qa-host)\/Cargo\.toml$/.test(file);
  const commands = (value, key) => {
    if (typeof value === "string") {
      for (const match of value.matchAll(retiredInvocation)) {
        const operation = /run-tests/i.test(match[0]) ? "run-tests" : "journeys run";
        found.push(key + " retired invocation " + operation);
      }
      for (const match of value.matchAll(executable)) {
        if (file === "crates/rightkit-qa/src/bin/rightkit-recover-journal.rs"
            && match[0] === "rightkit_qa::"
            && /^(?:storage::managed_root\(None\)|snapshot::recover_all\(&root\))/.test(value.slice(match.index + match[0].length))) continue;
        if (controlSource && match[0] === "rightkit_control::") continue;
        found.push(key + " " + match[0].trim().replace(/^[^\w@-]/, ""));
      }
    } else if (value && typeof value === "object") {
      for (const [k, v] of Object.entries(value)) commands(v, Array.isArray(value) ? key : key + "." + k);
    }
  };
  if (name === "rightkit-qa.toml") return ["legacy QA configuration"];
  if (name === "package.json") {
    const doc = JSON.parse(text);
    for (const field of ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies", "overrides", "resolutions"]) {
      for (const [alias, spec] of Object.entries(doc[field] ?? {})) {
        if (alias === "@rightkit/qa" || /^npm:@rightkit\/qa(?:@|$)/.test(spec)) found.push(field + "." + alias);
      }
    }
    commands(doc.scripts, "scripts");
    commands(doc.bin, "bin");
  } else if (name === "Cargo.toml") {
    const doc = loadTomlParse()(text);
    for (const [where, scope] of [["root", doc], ["workspace", doc.workspace], ...Object.entries(doc.target ?? {})]) {
      for (const kind of ["dependencies", "dev-dependencies", "build-dependencies"]) {
        for (const [alias, spec] of Object.entries(scope?.[kind] ?? {})) {
          const pkg = spec.package ?? alias;
          if (controlManifest && pkg === "rightkit-control") continue;
          if (retiredRust.has(pkg)) found.push([where, kind, alias, pkg].join("."));
        }
      }
    }
    if (Object.hasOwn(doc.features ?? {}, "qa-native")) found.push("features.qa-native");
    commands(doc.bin, "bin");
    commands(doc.scripts, "scripts");
    commands(doc.package?.metadata?.scripts, "package.metadata.scripts");
  } else if (name === "Cargo.lock") {
    for (const pkg of loadTomlParse()(text).package ?? []) {
      if (retiredRust.has(pkg.name)) found.push("locked " + pkg.name);
      for (const dep of pkg.dependencies ?? []) {
        const target = dep.split(" ")[0];
        if (retiredRust.has(target)) found.push(pkg.name + " depends on " + target);
      }
    }
  } else if (name === "journeys.toml") {
    const doc = loadTomlParse()(text);
    for (const j of doc.journey ?? []) {
      if (j.runner || j.adapter || j.entry) found.push("legacy selector " + j.id);
    }
    commands(doc.build, "build");
  } else if (name === ".gate.toml") {
    commands(loadTomlParse()(text), "gate");
  } else if (name.endsWith(".toml")) {
    commands(loadTomlParse()(text), "toml");
  } else {
    // Lock keys, workflow command lines, imports & direct calls. Deliberate
    // refusal fixtures in unit tests are never executable application routes.
    commands(sourceLines(file, text), "reference");
  }
  return found;
}

export function checkQAMigration(dir, { parent, commit }) {
  const git = (...args) => execFileSync("git", args, {
    cwd: dir, encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "pipe"],
  });
  const rows = git("diff", "--raw", "--no-abbrev", "--no-renames", "--diff-filter=AMT", "-z", parent, commit, "--").split("\0");
  const problems = [];
  for (let i = 0; i < rows.length - 1; i += 2) {
    const file = rows[i + 1];
    if (!manifests.has(path.posix.basename(file)) &&
        (!source.test(file) || /(?:\.test\.[cm]?[jt]sx?|_test\.go|_test\.py)$/.test(file) ||
         file === "scripts/ci/qa-migration.mjs")) continue;
    const [, mode, before, after] = rows[i].split(" ");
    if (mode !== "100644" && mode !== "100755") throw new Error("cannot verify QA routes of " + file);
    const previous = /^0+$/.test(before) ? [] : routes(file, git("cat-file", "blob", before));
    for (const route of routes(file, git("cat-file", "blob", after))) {
      const index = previous.indexOf(route);
      if (index < 0) problems.push(file + ": " + route);
      else previous.splice(index, 1);
    }
  }
  if (problems.length) throw new Error("new retired QA routes:\n" + problems.join("\n"));
  return { parent, commit };
}
