// The Linux install tarball of a command-line program: bin/<name>, a POSIX sh installer that runs without Node,
// LICENSE and README.txt, with a .sha256 beside it. The installer writes a manifest, and its uninstall removes only
// the listed paths inside the prefix. Names and sentences come from the app.
//   node linux-installer.mjs --config <installer.json> --binary <file> [--out <dir>]
import { createHash } from "node:crypto";
import fs from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { linuxArch } from "./linux-artifacts.mjs";

const NAME = /^[a-z0-9][a-z0-9._-]{0,60}$/;
const VERSION = /^\d+\.\d+\.\d+([-+][0-9A-Za-z.-]+)?$/;
const KEYS = ["name", "title", "kept", "next", "docs", "completions", "license", "out"];

export function validateLinuxInstallSpec(spec) {
  if (!spec || typeof spec !== "object" || Array.isArray(spec)) throw new Error("linux installer: the config must be an object");
  const unknown = Object.keys(spec).filter((key) => !KEYS.includes(key));
  if (unknown.length) throw new Error(`linux installer: unknown config key(s): ${unknown.join(", ")}`);
  if (typeof spec.name !== "string" || !NAME.test(spec.name)) throw new Error("linux installer: name must be a lower-case program name");
  const line = (key, fallback) => {
    const value = spec[key] ?? fallback;
    if (typeof value !== "string" || /[\x00-\x1f\x7f]/.test(value)) throw new Error(`linux installer: ${key} must be one line of text`);
    return value;
  };
  return {
    name: spec.name,
    title: line("title", spec.name),
    kept: line("kept", "Your own files are kept."),
    next: line("next", `${spec.name} --version`),
    docs: line("docs", ""),
    completions: spec.completions === true,
  };
}

// A wrong command line or a wrong system exits 2; a missing or broken input exits 1.
const misused = (message) => Object.assign(new Error(message), { exitCode: 2 });

const quote = (value) => "'" + String(value).replaceAll("'", "'\\''") + "'";

export function renderLinuxInstaller(spec) {
  const { name, title, kept, next, completions } = validateLinuxInstallSpec(spec);
  const lines = [
    "#!/usr/bin/env sh",
    "set -eu",
    "",
    `NAME=${quote(name)}`,
    `TITLE=${quote(title)}`,
    `KEPT=${quote(kept)}`,
    `NEXT=${quote(next)}`,
    "",
    'prefix="${HOME}/.local"',
    "mode=install",
    'tarball=""',
    'url=""',
    'want_sha=""',
    "system=0",
    "",
    `say() { printf '%s\\n' "$*"; }`,
    `die() { printf 'install.sh: %s\\n' "$*" >&2; exit 1; }`,
    "usage() {",
    "  cat <<'USAGE'",
    `${title} Linux installer.`,
    "",
    "  ./install.sh                         install from this unpacked folder for your user",
    "  ./install.sh --system                install for every user (root): /usr/local",
    "  ./install.sh --prefix DIR            install under DIR (bin/, share/)",
    `  ./install.sh --tarball FILE          install from a ${name}-*.tar.gz (checks FILE.sha256 if present)`,
    "  ./install.sh --url URL [--sha256 H]  download a tarball, verify, install",
    "  ./install.sh --uninstall [--system|--prefix DIR]",
    "",
    `Installs bin/${name}${completions ? ", shell completions for bash, zsh and fish," : ""} and a manifest`,
    `(share/${name}/install-manifest) that --uninstall reads. ${kept}`,
    "A folder under the prefix may be a link to a folder you own. With --system, or",
    "as root, no link that leads out of the prefix is followed.",
    "USAGE",
    "}",
    "",
    "while [ $# -gt 0 ]; do",
    '  case "$1" in',
    "    --system) system=1; prefix=/usr/local; shift ;;",
    '    --prefix) [ $# -ge 2 ] && [ -n "$2" ] || die "--prefix needs a directory"; prefix="$2"; shift 2 ;;',
    '    --tarball) [ $# -ge 2 ] || die "--tarball needs a file"; tarball="$2"; shift 2 ;;',
    '    --url) [ $# -ge 2 ] || die "--url needs a URL"; url="$2"; shift 2 ;;',
    '    --sha256) [ $# -ge 2 ] || die "--sha256 needs a hash"; want_sha="$2"; shift 2 ;;',
    "    --uninstall) mode=uninstall; shift ;;",
    "    -h|--help) usage; exit 0 ;;",
    '    *) die "unknown argument $1 (see --help)" ;;',
    "  esac",
    "done",
    "",
    '[ "$(uname -s)" = Linux ] || die "this installer is for Linux"',
    'if [ "$system" = 1 ] && [ "$(id -u)" != 0 ]; then',
    '  die "--system needs root (run it with sudo)"',
    "fi",
    "",
    'bindir="$prefix/bin"',
    'sharedir="$prefix/share/$NAME"',
    'manifest="$sharedir/install-manifest"',
    ...(completions
      ? [
          'bash_dir="$prefix/share/bash-completion/completions"',
          'zsh_dir="$prefix/share/zsh/site-functions"',
          'fish_dir="$prefix/share/fish/vendor_completions.d"',
        ]
      : []),
    "",
    "unset CDPATH",
    'real_prefix=""',
    "resolve_prefix() {",
    '  real_prefix="$(cd -P -- "$prefix" && pwd -P)" || die "cannot resolve $prefix"',
    '  real_prefix="${real_prefix%/}"',
    "}",
    "",
    // A user keeps folders elsewhere (dotfiles, a second disk): their own install follows such a link to a folder they
    // own. Root and --system follow none, or a user's link could steer a privileged write.
    "follow=0",
    'if [ "$system" = 0 ] && [ "$(id -u)" != 0 ]; then follow=1; fi',
    "",
    // The folder itself, or the nearest one that exists, with every link resolved.
    "within() {",
    '  up="$1"',
    '  while [ ! -e "$up" ] && [ ! -L "$up" ]; do up="$(dirname -- "$up")"; done',
    '  real="$(cd -P -- "$up" 2>/dev/null && pwd -P)" || return 1',
    '  case "$real/" in',
    '    "$real_prefix"/*) return 0 ;;',
    "  esac",
    '  [ "$follow" = 1 ] && [ -O "$real" ]',
    "}",
    "",
    "require_within() {",
    '  for folder in "$@"; do',
    '    within "$folder" || die "$folder leads outside $prefix"',
    "  done",
    "}",
    "",
    "listed() {",
    '  case "$1" in',
    '    "$prefix"/*) ;;',
    "    *) return 1 ;;",
    "  esac",
    '  case "/${1#"$prefix"/}/" in',
    "    */../*) return 1 ;;",
    "  esac",
    '  within "$(dirname -- "$1")"',
    "}",
    "",
    "uninstall() {",
    '  [ -f "$manifest" ] || die "nothing installed under $prefix (no $manifest)"',
    "  resolve_prefix",
    '  require_within "$sharedir"',
    "  left=0",
    "  while IFS= read -r path; do",
    '    [ -n "$path" ] || continue',
    '    if listed "$path"; then rm -f -- "$path"; else say "skipping $path (outside $prefix)"; left=1; fi',
    '  done < "$manifest"',
    '  [ "$left" = 0 ] || die "$TITLE is not fully removed: the files named above are left, and $manifest is kept"',
    '  rm -f -- "$manifest"',
    '  rmdir "$sharedir" 2>/dev/null || true',
    '  say "$TITLE removed from $prefix. $KEPT"',
    "}",
    "",
    'if [ "$mode" = uninstall ]; then',
    "  uninstall",
    "  exit 0",
    "fi",
    "",
    'work=""',
    'new_list=""',
    "cleanup() {",
    '  [ -z "$work" ] || rm -rf "$work"',
    '  [ -z "$new_list" ] || rm -f "$new_list"',
    "}",
    "trap cleanup EXIT",
    "trap 'exit 130' INT",
    "trap 'exit 143' TERM",
    "",
    `sha256_of() { sha256sum "$1" | awk '{print $1}'; }`,
    "",
    'if [ -n "$url" ]; then',
    '  command -v curl >/dev/null 2>&1 || die "--url needs curl"',
    '  work="$(mktemp -d)"',
    '  tarball="$work/$(basename "$url")"',
    '  say "Downloading $url"',
    `  curl -fsSL --proto '=https' --tlsv1.2 -o "$tarball" "$url" || die "download failed"`,
    '  if [ -z "$want_sha" ]; then',
    `    curl -fsSL --proto '=https' --tlsv1.2 -o "$tarball.sha256" "$url.sha256" 2>/dev/null || die "no checksum: pass --sha256 HASH or publish $url.sha256"`,
    `    want_sha="$(awk '{print $1}' "$tarball.sha256")"`,
    '    [ -n "$want_sha" ] || die "no checksum: pass --sha256 HASH or publish $url.sha256"',
    "  fi",
    "fi",
    "",
    'if [ -n "$tarball" ]; then',
    '  [ -f "$tarball" ] || die "no such file: $tarball"',
    '  if [ -z "$want_sha" ] && [ -f "$tarball.sha256" ]; then',
    `    want_sha="$(awk '{print $1}' "$tarball.sha256")"`,
    '    [ -n "$want_sha" ] || die "no hash in $tarball.sha256"',
    "  fi",
    '  if [ -n "$want_sha" ]; then',
    '    got="$(sha256_of "$tarball")"',
    '    [ "$got" = "$want_sha" ] || die "checksum mismatch for $tarball (expected $want_sha, got $got)"',
    '    say "Checksum OK"',
    "  else",
    '    say "warning: no checksum to verify $tarball against"',
    "  fi",
    '  [ -n "$work" ] || work="$(mktemp -d)"',
    '  tar -C "$work" -xzf "$tarball"',
    '  src="$(find "$work" -mindepth 1 -maxdepth 1 -type d -name "$NAME-*" | head -n 1)"',
    '  [ -n "$src" ] || die "the tarball has no $NAME-* folder"',
    "else",
    '  src="$(cd "$(dirname "$0")" && pwd)"',
    "fi",
    "",
    '[ -x "$src/bin/$NAME" ] || die "no bin/$NAME in $src"',
    '"$src/bin/$NAME" --version >/dev/null 2>&1 || die "the packaged binary does not run on this machine"',
    "",
    'mkdir -p "$prefix"',
    "resolve_prefix",
    completions ? 'require_within "$bindir" "$sharedir" "$bash_dir" "$zsh_dir" "$fish_dir"' : 'require_within "$bindir" "$sharedir"',
    "",
    'old_manifest=""',
    'if [ -f "$manifest" ]; then',
    '  old_manifest="$(cat "$manifest")"',
    "fi",
    "",
    completions ? 'mkdir -p "$bindir" "$sharedir" "$bash_dir" "$zsh_dir" "$fish_dir"' : 'mkdir -p "$bindir" "$sharedir"',
    'new_list="$(mktemp)"',
    'tmp_bin="$bindir/.$NAME.new.$$"',
    'rm -f -- "$tmp_bin"',
    'install -m 0755 "$src/bin/$NAME" "$tmp_bin"',
    // -T: a destination that is a link to a folder is replaced, never moved into.
    'mv -fT -- "$tmp_bin" "$bindir/$NAME"',
    `printf '%s\\n' "$bindir/$NAME" >> "$new_list"`,
    "",
    ...(completions
      ? [
          "complete_for() {",
          '  part="$2.new.$$"',
          '  rm -f -- "$part"',
          '  if "$bindir/$NAME" completion "$1" > "$part" 2>/dev/null; then',
          '    mv -fT -- "$part" "$2"',
          `    printf '%s\\n' "$2" >> "$new_list"`,
          "  else",
          '    rm -f "$part" "$2"',
          "  fi",
          "}",
          'complete_for bash "$bash_dir/$NAME"',
          'complete_for zsh "$zsh_dir/_$NAME"',
          'complete_for fish "$fish_dir/$NAME.fish"',
          "",
        ]
      : []),
    'if [ -n "$old_manifest" ]; then',
    `  printf '%s\\n' "$old_manifest" | while IFS= read -r path; do`,
    '    [ -n "$path" ] || continue',
    '    if ! grep -qxF -- "$path" "$new_list" && listed "$path"; then rm -f -- "$path"; fi',
    "  done",
    "fi",
    'mv -fT -- "$new_list" "$manifest"',
    'chmod 0644 "$manifest"',
    "",
    'version="$("$bindir/$NAME" --version 2>/dev/null || echo "$NAME")"',
    'say "Installed $version to $bindir/$NAME"',
    'case ":${PATH}:" in',
    '  *":$bindir:"*) ;;',
    `  *) say "Add $bindir to your PATH, for example: echo 'export PATH=\\"$bindir:\\$PATH\\"' >> ~/.profile" ;;`,
    "esac",
    'say "Next: $NEXT"',
  ];
  return `${lines.join("\n")}\n`;
}

export function renderLinuxInstallReadme(spec, { version, arch }) {
  const { title, next, docs } = validateLinuxInstallSpec(spec);
  return [
    `${title} ${version} for Linux (${arch})`,
    "",
    "Install for your user (no root; ~/.local/bin):   ./install.sh",
    "Install for every user (root; /usr/local/bin):   sudo ./install.sh --system",
    "Uninstall:                                       ./install.sh --uninstall",
    "                                                 (or: sudo ./install.sh --system --uninstall)",
    "",
    "Folders you have linked elsewhere are followed when you own the target; --system and root follow no link.",
    "",
    `Then run: ${next}`,
    ...(docs ? [`Docs: ${docs}`] : []),
    "",
  ].join("\n");
}

export function packLinuxInstaller({ spec, binary, license, outDir, run = spawnSync, log = console.log }) {
  const { name } = validateLinuxInstallSpec(spec);
  if (String(run("uname", ["-s"], { encoding: "utf8" }).stdout ?? "").trim() !== "Linux") throw misused("linux installer: build the Linux package on Linux");
  const program = path.resolve(binary);
  if (!fs.existsSync(program) || !fs.statSync(program).isFile()) throw new Error(`linux installer: no executable at ${binary}`);
  fs.accessSync(program, fs.constants.X_OK);
  const answer = run(program, ["--version"], { encoding: "utf8" });
  const version = String(answer.stdout ?? "").trim().split(/\s+/)[1];
  if (answer.status !== 0 || !VERSION.test(version ?? "")) throw new Error(`linux installer: ${binary} --version did not answer "<name> <version>"`);
  const arch = linuxArch(run);
  const folder = `${name}-${version}-linux-${arch}`;
  const file = `${folder}.tar.gz`;
  const out = path.resolve(outDir);
  const stage = fs.mkdtempSync(path.join(tmpdir(), "rk-linux-installer-"));
  try {
    const root = path.join(stage, folder);
    fs.mkdirSync(path.join(root, "bin"), { recursive: true });
    const put = (rel, mode, write) => {
      const target = path.join(root, rel);
      write(target);
      fs.chmodSync(target, mode);
    };
    fs.chmodSync(root, 0o755);
    fs.chmodSync(path.join(root, "bin"), 0o755);
    put(path.join("bin", name), 0o755, (t) => fs.copyFileSync(program, t));
    put("install.sh", 0o755, (t) => fs.writeFileSync(t, renderLinuxInstaller(spec)));
    put("LICENSE", 0o644, (t) => fs.copyFileSync(license, t));
    put("README.txt", 0o644, (t) => fs.writeFileSync(t, renderLinuxInstallReadme(spec, { version, arch })));
    fs.mkdirSync(out, { recursive: true });
    const tar = run("tar", ["-C", stage, "--owner=0", "--group=0", "--numeric-owner", "-czf", path.join(out, file), folder], { stdio: "inherit" });
    if (tar.status !== 0) throw new Error(`linux installer: tar failed (${tar.status})`);
  } finally {
    fs.rmSync(stage, { recursive: true, force: true });
  }
  const sha256 = createHash("sha256").update(fs.readFileSync(path.join(out, file))).digest("hex");
  fs.writeFileSync(path.join(out, `${file}.sha256`), `${sha256}  ${file}\n`);
  log(path.join(out, file));
  return { path: path.join(out, file), sha256, version, arch };
}

export function packFromArguments(args, deps = {}) {
  const given = {};
  for (let i = 0; i < args.length; i += 2) {
    const flag = { "--config": "config", "--binary": "binary", "--out": "out" }[args[i]];
    if (!flag || args[i + 1] === undefined) throw misused(`linux installer: unknown or incomplete argument ${args[i]}`);
    given[flag] = args[i + 1];
  }
  if (!given.config || !given.binary) throw misused("linux installer: --config and --binary are required");
  const spec = JSON.parse(fs.readFileSync(given.config, "utf8"));
  const beside = (rel) => path.resolve(path.dirname(path.resolve(given.config)), rel);
  if (!spec.license) throw new Error("linux installer: the config names no license file");
  if (!given.out && !spec.out) throw misused("linux installer: pass --out or set out in the config");
  return packLinuxInstaller({ spec, binary: given.binary, license: beside(spec.license), outDir: given.out ?? beside(spec.out), ...deps });
}

if (process.argv[1] && fs.existsSync(process.argv[1]) && fs.realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    packFromArguments(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(error.exitCode ?? 1);
  }
}
