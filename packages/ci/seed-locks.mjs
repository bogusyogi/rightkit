// Inline this function in hosted jobs. Only fixed Cargo arguments are executed.
export function seedLocks() {
  const fs = require("node:fs");
  const path = require("node:path");
  const root = fs.realpathSync(".");
  const system = { win32: "windows", darwin: "macos", linux: "linux" }[process.platform];
  if (!fs.existsSync("gate.json")) return;
  const seen = new Set();
  for (const check of JSON.parse(fs.readFileSync("gate.json", "utf8")).checks ?? []) {
    if (check.systems?.length && !check.systems.includes(system)) continue;
    const match = /^cargo metadata --locked --offline --format-version 1(?: --manifest-path (.+))?$/.exec(check.cmd);
    if (!match) continue;
    const cwd = fs.realpathSync(path.resolve(check.dir ?? "."));
    const manifest = fs.realpathSync(path.resolve(cwd, match[1] ?? "Cargo.toml"));
    for (const file of [cwd, manifest]) {
      const rel = path.relative(root, file);
      if (rel === ".." || rel.startsWith(".." + path.sep) || path.isAbsolute(rel)) throw new Error("Cargo input outside checkout");
    }
    const key = JSON.stringify([cwd, manifest]);
    if (seen.has(key)) continue;
    seen.add(key);
    require("node:child_process").execFileSync("cargo", ["fetch", "--locked", "--manifest-path", manifest], { cwd, stdio: "inherit" });
  }
}
