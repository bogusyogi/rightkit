import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import { parse as parseToml } from "smol-toml";

const EXACT = /^\d+\.\d+\.\d+$/;

export function readPins(root, read = (p) => (existsSync(p) ? readFileSync(p, "utf8") : null)) {
  const pkgText = read(join(root, "package.json"));
  const pkg = pkgText ? JSON.parse(pkgText) : {};
  const nodeFile = read(join(root, ".node-version"))?.trim().replace(/^v/, "");
  const node = nodeFile || String(pkg.engines?.node ?? "").trim() || null;
  const pm = /^pnpm@(\d+\.\d+\.\d+)/.exec(pkg.packageManager ?? "");
  const tomlText = read(join(root, "rust-toolchain.toml"));
  const rust = tomlText ? (parseToml(tomlText).toolchain?.channel ?? null) : null;
  return { node, pnpm: pm ? pm[1] : null, rust };
}

export function resolveNodeVersion(spec, index) {
  if (!spec) return null;
  const clean = spec.replace(/^[v^~=]+/, "").replace(/\.x\b/g, "").replace(/\.\*/g, "");
  if (EXACT.test(clean)) return clean;
  const m = /^(\d+)(?:\.(\d+))?/.exec(clean);
  if (!m) throw new Error(`cannot resolve Node pin ${JSON.stringify(spec)}`);
  const found = index.map((e) => e.version.replace(/^v/, "")).filter((v) => {
    const [a, b] = v.split(".");
    return a === m[1] && (m[2] === undefined || b === m[2]);
  }).sort((x, y) => x.split(".").map(Number).reduce((d, n, i) => d || n - Number(y.split(".")[i]), 0) * -1);
  if (!found.length) throw new Error(`no Node release matches ${JSON.stringify(spec)}`);
  return found[0];
}

export function nodeArch(arch = process.arch) {
  const a = { x64: "x64", arm64: "arm64", arm: "armv7l" }[arch];
  if (!a) throw new Error(`unsupported CPU architecture ${arch}`);
  return a;
}

export function findLockroots(root, readDir = (d) => readdirSync(d, { withFileTypes: true })) {
  const out = [];
  const walk = (dir) => {
    const entries = readDir(dir);
    if (entries.some((e) => e.isFile() && e.name === "pnpm-lock.yaml")) out.push(relative(root, dir) || ".");
    for (const e of entries) {
      if (e.isDirectory() && !["node_modules", ".git", "target"].includes(e.name) && !e.name.startsWith(".")) walk(join(dir, e.name));
    }
  };
  walk(root);
  return out.sort();
}

const APT_PACKAGE = /^[a-z0-9][a-z0-9+.-]*$/;
const SETUP_KEYS = ["packageDir", "apt", "systemNode", "chromiumFrom", "fetch"];
const CHROMIUM_WRAPPER = `set -e
[ ! -x /usr/bin/chromium ] && [ -d "$1" ] || exit 0
chrome="$(find "$1" -type f -name chrome -path '*chrome-linux*' | head -n 1)"
[ -n "$chrome" ] || exit 0
sudo=""
[ "$(id -u)" -eq 0 ] || sudo=sudo
printf '#!/bin/sh\\nexec "%s" --no-sandbox --headless=new --disable-gpu "$@"\\n' "$chrome" | $sudo tee /usr/bin/chromium >/dev/null
$sudo chmod 0755 /usr/bin/chromium`;

export function readSetupConfig(text) {
  const config = JSON.parse(text);
  const unknown = Object.keys(config).filter((key) => !SETUP_KEYS.includes(key));
  if (unknown.length) throw new Error(`linux setup: unknown config key(s): ${unknown.join(", ")}`);
  // A config lists everything its setup does, so the pnpm store is warmed only when it says so.
  return { packageDir: config.packageDir ?? null, aptPackages: config.apt ?? [], systemNode: config.systemNode === true, chromiumFrom: config.chromiumFrom ?? null, fetch: config.fetch === true };
}

export function setup({ root, home = homedir(), arch = process.arch, run, fetchText, log = () => {}, env = process.env, dryRun = false, packageDir = null, aptPackages = [], systemNode = false, chromiumFrom = null, fetch = true, uid = process.getuid?.() } = {}) {
  root = resolve(root);
  const pins = readPins(root);
  if (packageDir) {
    const own = readPins(resolve(root, packageDir));
    pins.node = own.node ?? pins.node;
    pins.pnpm = own.pnpm ?? pins.pnpm;
  }
  const refused = aptPackages.filter((name) => !APT_PACKAGE.test(name));
  if (refused.length) throw new Error(`linux setup: not an apt package name: ${refused.join(", ")}`);
  const bin = join(home, ".local", "bin");
  const steps = [];
  const sh = (cmd, args, opts = {}) => {
    steps.push([cmd, ...args].join(" "));
    if (dryRun) return { status: 0, stdout: "" };
    const r = run(cmd, args, { cwd: root, ...opts, env: { ...env, ...opts.env, PATH: `${bin}:${join(home, ".cargo", "bin")}:${opts.env?.PATH ?? env.PATH ?? ""}` } });
    if (r.status !== 0) throw new Error(`${cmd} ${args.join(" ")} failed (${r.status})`);
    return r;
  };
  const probe = (cmd, args) => { try { return (run(cmd, args, { cwd: root, env: { ...env, PATH: `${bin}:${join(home, ".cargo", "bin")}:${env.PATH ?? ""}` } }).stdout ?? "").trim(); } catch { return ""; } };

  const asRoot = (cmd, args, opts) => (uid === 0 ? sh(cmd, args, opts) : sh("sudo", [cmd, ...args], opts));
  if (aptPackages.length) {
    log("apt packages");
    asRoot("apt-get", ["update", "-y"], { stdio: "inherit" });
    asRoot("apt-get", ["install", "-y", "--no-install-recommends", ...aptPackages], { stdio: "inherit" });
  }

  if (pins.node) {
    const exact = EXACT.test(pins.node.replace(/^v/, ""));
    const version = dryRun && !exact ? null : resolveNodeVersion(pins.node, exact ? [] : JSON.parse(fetchText("https://nodejs.org/dist/index.json")));
    if (dryRun && !version) steps.push(`(install Node ${pins.node})`);
    if (version && probe("node", ["--version"]) !== `v${version}`) {
      const name = `node-v${version}-linux-${nodeArch(arch)}`;
      const dest = join(home, ".local");
      log(`Node ${version}`);
      sh("sh", ["-c", `set -e; mkdir -p "${dest}/lib" "${bin}"; cd "$(mktemp -d)"; curl -fsSLO https://nodejs.org/dist/v${version}/${name}.tar.xz; curl -fsSL https://nodejs.org/dist/v${version}/SHASUMS256.txt | grep " ${name}.tar.xz$" | sha256sum -c -; rm -rf "${dest}/lib/${name}"; tar -xJf ${name}.tar.xz -C "${dest}/lib"; for b in node npm npx corepack; do [ -e "${dest}/lib/${name}/bin/$b" ] && ln -sfn "${dest}/lib/${name}/bin/$b" "${bin}/$b"; done`]);
    }
  }
  if (pins.pnpm && probe("pnpm", ["--version"]) !== pins.pnpm) {
    log(`pnpm ${pins.pnpm}`);
    if (dryRun || probe("corepack", ["--version"])) {
      // corepack resolves the folder's real path and fails when it is absent.
      if (!dryRun) mkdirSync(bin, { recursive: true });
      sh("corepack", ["enable", "--install-directory", bin]);
      sh("corepack", ["prepare", `pnpm@${pins.pnpm}`, "--activate"]);
    } else sh("npm", ["install", "-g", `pnpm@${pins.pnpm}`, "--prefix", join(home, ".local")]);
  }
  if (pins.rust) {
    if (!probe("rustup", ["--version"])) {
      log("rustup");
      sh("bash", ["-c", "set -o pipefail; curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none"]);
    }
    log(`Rust ${pins.rust}`);
    sh("rustup", ["toolchain", "install", "--profile", "minimal"]);
  }
  if (systemNode) {
    const real = dryRun ? "" : probe("sh", ["-c", 'readlink -f "$(command -v node)"']);
    if (dryRun) steps.push("(copy node to /usr/local/bin when it is outside /usr)");
    else if (!real) throw new Error("linux setup: node is not on PATH");
    else if (!real.startsWith("/usr/")) asRoot("install", ["-m", "0755", real, "/usr/local/bin/node"]);
  }
  if (chromiumFrom) sh("sh", ["-c", CHROMIUM_WRAPPER, "sh", chromiumFrom]);
  const lockroots = fetch ? findLockroots(root) : [];
  for (const lr of lockroots) {
    const dir = resolve(root, lr);
    log(`pnpm store: ${lr}`);
    const vstore = dryRun ? join(tmpdir(), "rk-vstore") : mkdtempSync(join(tmpdir(), "rk-vstore-"));
    try { sh("pnpm", ["fetch", "--ignore-scripts", "--virtual-store-dir", vstore, "--modules-dir", join(vstore, "node_modules")], { cwd: dir }); } finally { if (!dryRun) rmSync(vstore, { recursive: true, force: true }); }
  }
  return { pins, lockroots, steps };
}
