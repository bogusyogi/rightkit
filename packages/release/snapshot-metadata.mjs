import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { CARGO_REFUSAL_STATUS } from "./cargo-ledger.mjs";
import { GATE_COMMIT_ENV } from "./gate-seam.mjs";

export const CARRIED_METADATA_REFUSED = "RK_SNAPSHOT_CARRIED_REFUSED";

const real = (p) => { try { return fs.realpathSync.native(p); } catch { return path.resolve(p); } };
const within = (child, parent) => { const rel = path.relative(parent, child); return rel === "" || !(rel === ".." || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)); };

export function cargoWorkspaceFacts({ root, stdout, realpath = fs.realpathSync }) {
  const metadata = JSON.parse(stdout);
  if (typeof metadata?.workspace_root !== "string" || !Array.isArray(metadata.packages)) throw new Error("cargo metadata lacks workspace_root or packages");
  const resolve = (p) => { try { return realpath(p); } catch { return path.resolve(p); } };
  const rootPath = resolve(root);
  const relative = (absolute) => {
    if (!path.isAbsolute(absolute)) throw new Error(`cargo metadata path ${absolute} is not absolute`);
    const resolved = resolve(absolute);
    if (!within(resolved, rootPath)) throw new Error(`cargo metadata path ${absolute} is outside the repository`);
    return path.relative(rootPath, resolved).replaceAll(path.sep, "/") || ".";
  };
  const cargoDir = relative(metadata.workspace_root);
  const members = metadata.packages.map((pkg) => {
    if (typeof pkg?.name !== "string" || !pkg.name || typeof pkg.manifest_path !== "string") throw new Error("cargo metadata package lacks name or manifest_path");
    const dir = relative(path.dirname(pkg.manifest_path));
    const kinds = (t) => Array.isArray(t.kind) ? t.kind : [];
    const unconditional = (t) => !(t["required-features"] ?? t.required_features ?? []).length;
    const targets = pkg.targets ?? [];
    const bins = targets.filter((t) => kinds(t).includes("bin") && unconditional(t)).map((t) => t.name).sort();
    const testLinksBins = targets.some((t) => kinds(t).includes("test") && t.test !== false && unconditional(t));
    return { name: pkg.name, dir, manifest: path.posix.join(dir, "Cargo.toml"), publish: !(Array.isArray(pkg.publish) && pkg.publish.length === 0), bins, testLinksBins };
  }).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  return { cargoDir, members };
}

const load = createRequire(import.meta.url);

export function cargoWorkspaceTopology({ root, dir, cargoHome, fsApi = fs, parse = (source) => load("smol-toml").parse(source) }) {
  try {
    const base = fsApi.realpathSync(root);
    const workspace = path.resolve(base, dir);
    if (!within(workspace, base) || !path.isAbsolute(cargoHome ?? "")) return null;
    const files = new Map();
    const targetDirs = new Map();
    const snapshotName = (absolute) => path.relative(base, absolute).replaceAll(path.sep, "/") || ".";
    const stat = (absolute) => {
      let entry;
      try { entry = fsApi.lstatSync(absolute); } catch (error) { if (error.code === "ENOENT" || error.code === "ENOTDIR") return null; throw error; }
      if (entry.isSymbolicLink() || path.relative(absolute, fsApi.realpathSync(absolute))) throw new Error("linked Cargo discovery input");
      return entry;
    };
    const read = (absolute) => {
      const key = within(absolute, base) ? snapshotName(absolute) : absolute;
      const entry = stat(absolute);
      if (entry && !entry.isFile()) throw new Error("Cargo discovery input is not a regular file");
      const bytes = entry ? fsApi.readFileSync(absolute) : null;
      files.set(key, bytes ? createHash("sha256").update(bytes).digest("hex") : null);
      return bytes;
    };
    const local = (at, value) => {
      if (typeof value !== "string" || !value || /[:\\\0]/.test(value) || path.isAbsolute(value)) throw new Error("nonportable Cargo path");
      const resolved = path.resolve(at, value);
      if (!within(resolved, base)) throw new Error("Cargo path escapes snapshot");
      return resolved;
    };
    const inspectConfig = (configDir) => {
      for (const name of ["config", "config.toml"]) {
        const bytes = read(path.join(configDir, name));
        if (!bytes) continue;
        const config = parse(String(bytes));
        if (config.paths !== undefined || config.patch !== undefined || config.include !== undefined) throw new Error("Cargo config extends the discovery read set");
      }
    };
    for (let at = workspace; ; at = path.dirname(at)) {
      inspectConfig(path.join(at, ".cargo"));
      read(path.join(at, "rust-toolchain"));
      read(path.join(at, "rust-toolchain.toml"));
      if (within(at, base)) read(path.join(at, "Cargo.lock"));
      else if (read(path.join(at, "Cargo.toml"))) return null;
      if (path.dirname(at) === at) break;
    }
    inspectConfig(cargoHome);
    const target = (absolute) => {
      const entry = stat(absolute);
      targetDirs.set(snapshotName(absolute), entry ? (entry.isDirectory() ? "dir" : entry.isFile() ? "file" : "other") : null);
      return entry;
    };
    const manifests = new Set();
    const includeAncestors = (start) => {
      for (let at = start; within(at, base); at = path.dirname(at)) {
        manifests.add(path.join(at, "Cargo.toml"));
        if (at === base) break;
      }
    };
    includeAncestors(workspace);
    for (const absolute of manifests) {
      const bytes = read(absolute);
      if (!bytes) {
        if (absolute === path.join(workspace, "Cargo.toml")) return null;
        continue;
      }
      const at = path.dirname(absolute);
      const doc = parse(String(bytes));
      const follow = (parent, value) => {
        const member = local(parent, value);
        if (!stat(path.join(member, "Cargo.toml"))?.isFile()) throw new Error("Cargo dependency or member manifest is missing");
        includeAncestors(member);
      };
      for (const name of ["members", "exclude", "default-members"]) {
        const entries = doc.workspace?.[name] ?? [];
        if (!Array.isArray(entries) || entries.some((item) => typeof item !== "string" || /[*?\[\]{}]/.test(item))) return null;
        if (name !== "exclude") for (const member of entries) follow(at, member);
        else for (const member of entries) local(at, member);
      }
      const dependencyTables = [doc.workspace?.dependencies, doc.replace, ...Object.values(doc.patch ?? {})];
      for (const holder of [doc, ...Object.values(doc.target ?? {})]) {
        for (const name of ["dependencies", "build-dependencies", "dev-dependencies", "build_dependencies", "dev_dependencies"]) dependencyTables.push(holder[name]);
      }
      for (const dependencies of dependencyTables) for (const spec of Object.values(dependencies ?? {})) {
        if (spec?.path !== undefined) follow(at, spec.path);
      }
      if (!doc.package) continue;
      if (doc.package.workspace !== undefined) follow(at, doc.package.workspace);
      if (typeof doc.package.build === "string") target(local(at, doc.package.build));
      for (const name of ["lib", "bin", "test", "bench", "example"]) {
        for (const declared of [].concat(doc[name] ?? [])) if (declared.path !== undefined) target(local(at, declared.path));
      }
      for (const name of ["build.rs", "src/lib.rs", "src/main.rs"]) target(path.join(at, name));
      for (const name of ["src/bin", "tests", "benches", "examples"]) {
        const location = path.join(at, name);
        if (!target(location)?.isDirectory()) continue;
        for (const entry of fsApi.readdirSync(location, { withFileTypes: true })) {
          const candidate = path.join(location, entry.name);
          if (entry.name.endsWith(".rs")) target(candidate);
          else if (entry.isDirectory() || entry.isSymbolicLink()) target(path.join(candidate, "main.rs"));
        }
      }
    }
    const sorted = (entries) => [...entries].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
    return createHash("sha256").update(JSON.stringify([sorted(files), sorted(targetDirs)])).digest("hex");
  } catch {
    return null;
  }
}

function flagsOf(rest, spec) {
  const found = new Map();
  for (let i = 0; i < rest.length; i += 1) {
    const w = rest[i];
    if (!Object.hasOwn(spec, w) || found.has(w)) return null;
    if (spec[w] === "value") {
      const v = rest[i + 1];
      if (typeof v !== "string" || v === "" || v.startsWith("-")) return null;
      found.set(w, v); i += 1;
    } else found.set(w, true);
  }
  return found;
}

export function carriedScanRefusal(words, { checkout = null } = {}) {
  if (!Array.isArray(words) || !words.every((w) => typeof w === "string")) return "the argv is not a list of words";
  const [sub, ...rest] = words;
  const pathProblem = (flag, value, kind) => {
    if (!path.isAbsolute(value)) return `${flag} ${value} is not absolute`;
    if (checkout === null) return null;
    let stat; try { stat = fs.statSync(value); } catch { return `${flag} ${value} does not exist`; }
    if (kind === "file" ? !stat.isFile() : !stat.isDirectory()) return `${flag} ${value} is not ${kind === "file" ? "a file" : "a directory"}`;
    return within(real(value), real(checkout)) ? `${flag} ${value} is inside the live checkout ${checkout}` : null;
  };
  if (sub === "metadata") {
    const f = flagsOf(rest, { "--no-deps": "flag", "--locked": "flag", "--frozen": "flag", "--offline": "flag", "--format-version": "value" });
    if (f === null) return "`metadata` takes only --no-deps, --locked, --frozen, --offline and --format-version 1, each once";
    if (f.has("--format-version") && f.get("--format-version") !== "1") return "`metadata` takes --format-version 1 only";
    if (!f.has("--no-deps") && !f.has("--locked") && !f.has("--frozen")) return "`metadata` with dependencies must be --locked or --frozen";
    return null;
  }
  if (sub === "fetch") return rest.length === 1 && rest[0] === "--locked" ? null : "`fetch` is admitted as `fetch --locked` only";
  if (sub === "deny") {
    if (rest.at(-1) !== "check") return "`deny` must end with `check`, with nothing after it";
    const f = flagsOf(rest.slice(0, -1), { "--frozen": "flag", "--metadata-path": "value", "--config": "value" });
    if (f === null) return "`deny` takes only --frozen, --metadata-path <file> and --config <file> before `check`, each once, spaced form";
    for (const flag of ["--metadata-path", "--config"]) if (f.has(flag)) { const problem = pathProblem(flag, f.get(flag), "file"); if (problem) return problem; }
    return null;
  }
  if (sub === "fmt") {
    const shapeOk = (rest.length === 3 && rest[0] === "-p" && rest[1] !== "" && !rest[1].startsWith("-") && rest[2] === "--check") || (rest.length === 2 && rest[0] === "--all" && rest[1] === "--check");
    return shapeOk ? null : "`fmt` is admitted as `fmt -p <unit> --check` or `fmt --all --check` only";
  }
  if (sub === "audit") {
    const f = flagsOf(rest, { "--db": "value", "--no-fetch": "flag" });
    if (f === null || f.size !== 2 || !f.has("--db") || !f.has("--no-fetch")) return "`audit` is admitted as `audit --db <dir> --no-fetch` only";
    return pathProblem("--db", f.get("--db"), "directory");
  }
  if (sub === "package") {
    const unit = rest[1];
    const tail = rest.slice(2);
    const shapeOk = rest[0] === "-p" && typeof unit === "string" && unit !== "" && !unit.startsWith("-") && new Set(tail).size === tail.length && tail.every((w) => ["--list", "--locked", "--allow-dirty"].includes(w)) && tail.includes("--list") && tail.includes("--locked");
    return shapeOk ? null : "`package` is admitted as `package -p <unit> --list --locked [--allow-dirty]` only";
  }
  return `\`cargo ${words.join(" ")}\` is not one of the carried read-only shapes (metadata, fetch --locked, deny, audit --db --no-fetch, fmt --check, package -p <unit> --list --locked)`;
}

export const carriedReadOnlyScan = (words, options) => carriedScanRefusal(words, options) === null;

export function directReadSpawn({ spawn, cargoCommand, snapshotRoot, directPath, pathKey = "PATH", tmpRoot, env, err = () => {}, memo = null, isAsync = false, served = null }) {
  const prefix = cargoCommand.slice(1);
  const refused = (code, message) => { err(`rightkit-gate: ${code}: ${message}`); return { status: CARGO_REFUSAL_STATUS, signal: null, error: null, stdout: "", stderr: `rightkit-gate: ${code}: ${message}\n` }; };
  const wrapped = (cmd, args, opts = {}) => {
    const cargo = cmd === cargoCommand[0] && prefix.every((w, i) => args[i] === w);
    if (!cargo || typeof opts.cwd !== "string" || !within(real(opts.cwd), real(snapshotRoot))) return spawn(cmd, args, opts);
    if (opts.env && typeof opts.env[GATE_COMMIT_ENV] === "string" && opts.env[GATE_COMMIT_ENV]) return spawn(cmd, args, opts);
    const words = args.slice(prefix.length);
    const shape = words.length === 1 && words[0] === "--version" ? null : carriedScanRefusal(words);
    if (shape !== null) return refused(CARRIED_METADATA_REFUSED, `\`cargo ${words.join(" ")}\` would run inside the managed snapshot ${snapshotRoot} and is not one of the read-only shapes Class A runs directly (GC-A11): ${shape}`);
    const memoKey = memo && words[0] === "metadata" && opts.stdoutFile === undefined ? `${real(opts.cwd)}\0${words.join(" ")}` : null;
    if (memoKey !== null && memo.has(memoKey)) { const hit = { ...memo.get(memoKey) }; return isAsync ? Promise.resolve(hit) : hit; }
    const remember = (result) => { if (memoKey !== null && result && !result.error && result.status === 0 && typeof result.stdout === "string") memo.set(memoKey, { status: 0, signal: null, error: null, stdout: result.stdout, stderr: result.stderr ?? "" }); return result; };
    if (typeof served === "function" && words[0] === "metadata" && opts.stdoutFile === undefined) {
      let answer = null; try { answer = served({ cwd: opts.cwd, args: words }); } catch { answer = null; }
      if (answer && answer.status === 0 && typeof answer.stdout === "string") { const r = remember({ status: 0, signal: null, error: null, stdout: answer.stdout, stderr: answer.stderr ?? "" }); return isAsync ? Promise.resolve(r) : r; }
    }
    let scratch;
    try { fs.mkdirSync(tmpRoot, { recursive: true }); scratch = fs.mkdtempSync(path.join(tmpRoot, "rk-class-a-cargo-")); }
    catch (e) { return refused("RK_CLASS_A_SCRATCH", `cannot create a scratch target under ${tmpRoot}: ${e.message}`); }
    const childEnv = { ...env, ...(opts.env ?? {}), [pathKey]: directPath, CARGO_TARGET_DIR: scratch };
    const cleanup = () => { try { fs.rmSync(scratch, { recursive: true, force: true }); } catch {  } };
    let r;
    try { r = spawn("cargo", words, { ...opts, env: childEnv }); }
    catch (e) { cleanup(); throw e; }
    if (r && typeof r.then === "function") return r.then(remember).finally(cleanup);
    cleanup();
    return remember(r);
  };
  wrapped.underlying = spawn;
  return wrapped;
}
