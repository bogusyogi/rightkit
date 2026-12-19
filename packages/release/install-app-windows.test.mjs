import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import path from "node:path";
import test from "node:test";
import { installAppWindows } from "./install-app-windows.mjs";
import { previousPathOf } from "./in-place-install.mjs";

// An in-memory Windows file system: enough for the installer mode's backup, run and checks.
function memfs(files) {
  const key = (p) => path.win32.normalize(p).toLowerCase();
  const map = new Map(Object.entries(files).map(([p, v]) => [key(p), v]));
  const dirOf = (p) => [...map.keys()].some((k) => k.startsWith(`${key(p)}\\`));
  const stat = (p) => {
    const f = map.get(key(p));
    if (f) return { size: f.data.length, mtimeMs: f.mtimeMs, ctimeMs: f.ctimeMs ?? f.mtimeMs, isFile: () => true, isDirectory: () => false, isSymbolicLink: () => false };
    if (dirOf(p)) return { size: 0, mtimeMs: 0, isFile: () => false, isDirectory: () => true, isSymbolicLink: () => false };
    throw Object.assign(new Error(`ENOENT ${p}`), { code: "ENOENT" });
  };
  return {
    map, key,
    existsSync: (p) => map.has(key(p)) || dirOf(p),
    statSync: stat, lstatSync: stat,
    readFileSync: (p) => { const f = map.get(key(p)); if (!f) throw new Error(`ENOENT ${p}`); return f.data; },
    copyFileSync: (a, b) => map.set(key(b), { ...map.get(key(a)) }),
    mkdirSync: () => {}, rmdirSync: () => {},
    rmSync: (p) => { for (const k of [...map.keys()]) if (k === key(p) || k.startsWith(`${key(p)}\\`)) map.delete(k); },
  };
}
const opts = { installer: "C:\\dl\\Pulse-Setup.exe", dest: "C:\\Users\\a\\AppData\\Local\\Programs\\Pulse", exe: "Pulse.exe", payload: [] };
const exe = `${opts.dest}\\Pulse.exe`;
const sha = (data) => createHash("sha256").update(data).digest("hex");

test("an installer that exits 0 but leaves the exe untouched is refused, not reported as replaced", () => {
  const fs = memfs({ [opts.installer]: { data: Buffer.from("setup"), mtimeMs: 1 }, [exe]: { data: Buffer.from("old"), mtimeMs: 100 } });
  const events = [];
  assert.throws(() => installAppWindows(opts, { platform: "win32", fs, run: () => ({ status: 0 }), event: (name) => events.push(name) }),
    (error) => error.code === "installer-noop" && /left .*Pulse\.exe untouched/.test(error.message));
  assert.ok(!events.includes("replaced"));
});

test("an installer that writes the exe is reported with the old and new digests", () => {
  const fs = memfs({ [opts.installer]: { data: Buffer.from("setup"), mtimeMs: 1 }, [exe]: { data: Buffer.from("old"), mtimeMs: 100 } });
  const events = [];
  const run = () => { fs.map.set(fs.key(exe), { data: Buffer.from("new"), mtimeMs: 200 }); return { status: 0 }; };
  installAppWindows(opts, { platform: "win32", fs, run, event: (name, data) => events.push({ name, ...data }) });
  const replaced = events.find((e) => e.name === "replaced");
  assert.equal(replaced.sha256, sha("new"));
  assert.equal(replaced.previousSha256, sha("old"));
});

test("an installer that rewrites a payload file but leaves the exe untouched is refused and the payload is rolled back", () => {
  const dll = `${opts.dest}\\resources.dll`;
  const previous = previousPathOf(opts.dest);
  const fs = memfs({
    [opts.installer]: { data: Buffer.from("setup"), mtimeMs: 1 },
    [exe]: { data: Buffer.from("old-exe"), mtimeMs: 100, ctimeMs: 100 },
    [dll]: { data: Buffer.from("resources-v1"), mtimeMs: 100 },
  });
  const run = () => { fs.map.set(fs.key(dll), { data: Buffer.from("resources-v2"), mtimeMs: 200 }); return { status: 0 }; };
  assert.throws(() => installAppWindows({ ...opts, payload: ["resources.dll"] }, { platform: "win32", fs, run }),
    (error) => error.code === "installer-noop" && /restored the 2 payload file/.test(error.message));
  assert.equal(fs.map.get(fs.key(dll)).data.toString(), "resources-v1");
  assert.equal(fs.map.get(fs.key(exe)).data.toString(), "old-exe");
  assert.ok(![...fs.map.keys()].some((k) => k.startsWith(`${fs.key(previous)}\\`) || k === fs.key(previous)));
});

test("reinstalling the same build still counts: NSIS keeps the mtime, but the rewrite moves the NTFS change time", () => {
  const fs = memfs({ [opts.installer]: { data: Buffer.from("setup"), mtimeMs: 1 }, [exe]: { data: Buffer.from("same"), mtimeMs: 100, ctimeMs: 100 } });
  const run = () => { fs.map.set(fs.key(exe), { data: Buffer.from("same"), mtimeMs: 100, ctimeMs: 300 }); return { status: 0 }; };
  assert.equal(installAppWindows(opts, { platform: "win32", fs, run }).ok, true);
});
