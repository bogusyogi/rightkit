import childProcess from "node:child_process";
import fs from "node:fs";
import module from "node:module";

export function unwrapCmdShim(cmd, args) {
  if (!/(^|[\\/])cmd\.exe$/i.test(String(cmd)) || !Array.isArray(args)) return { cmd: String(cmd), args };
  const at = args.findIndex((a) => /^\/c$/i.test(String(a)));
  if (at < 0 || at + 1 >= args.length) return { cmd: String(cmd), args };
  let line = String(args[at + 1]);
  if (line.startsWith('""') && line.endsWith('"') && line.length >= 3) line = line.slice(1, -1);
  const m = /^"([^"]+)"(?:\s+(.*))?$/.exec(line) ?? /^(\S+)(?:\s+(.*))?$/.exec(line);
  if (!m) return { cmd: String(cmd), args };
  return { cmd: m[1], args: m[2] ? m[2].split(/\s+/).filter(Boolean) : [] };
}

let installed = false;

export function installSpawnLedger(env = process.env) {
  const file = env.RK_GATE_SPAWN_LEDGER;
  if (installed || typeof file !== "string" || file === "") return false;
  installed = true;
  const write = (entry) => { try { fs.appendFileSync(file, `${JSON.stringify(entry)}\n`); } catch {  } };
  const describe = (cmd, args, options) => {
    const raw = Array.isArray(args) ? args.map(String) : [];
    const { cmd: logical, args: argv } = unwrapCmdShim(cmd, raw);
    const opts = Array.isArray(args) ? options : args;
    return { cmd: logical, args: argv.join("\u0000").length > 4000 ? [...argv.slice(0, 40), `... ${argv.length} args`] : argv, cwd: typeof opts?.cwd === "string" ? opts.cwd : process.cwd() };
  };
  for (const name of ["spawnSync", "execFileSync", "execSync"]) {
    const orig = childProcess[name];
    childProcess[name] = function ledgered(cmd, args, options) {
      const started = Date.now();
      let status = null;
      try { const r = orig.apply(this, arguments); status = r && typeof r === "object" && "status" in r ? r.status : 0; return r; }
      catch (error) { status = error?.status ?? "throw"; throw error; }
      finally { write({ pid: process.pid, at: new Date(started).toISOString(), ms: Date.now() - started, sync: true, ...describe(cmd, name === "execSync" ? [] : args, name === "execSync" ? args : options), status }); }
    };
  }
  for (const name of ["spawn", "execFile", "exec", "fork"]) {
    const orig = childProcess[name];
    childProcess[name] = function ledgered(cmd, args, options) {
      const started = Date.now();
      const child = orig.apply(this, arguments);
      const base = { pid: process.pid, at: new Date(started).toISOString(), sync: false, ...describe(name === "fork" ? process.execPath : cmd, name === "fork" ? [cmd, ...(Array.isArray(args) ? args : [])] : name === "exec" ? [] : args, name === "exec" ? args : options) };
      if (child && typeof child.once === "function") child.once("close", (code, signal) => write({ ...base, ms: Date.now() - started, status: code ?? signal }));
      else write({ ...base, ms: null, status: null });
      return child;
    };
  }
  module.syncBuiltinESMExports();
  return true;
}
