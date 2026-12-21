#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
// Azure Artifact Signing reads the Azure CLI's token cache, which Windows encrypts to the signed-in desktop logon session.
// A process started over SSH has no such session (az: 0x80070520, ERROR_NO_SUCH_LOGON_SESSION), so signing from the Mac
// with `win "<cmd>"` always failed with a misleading "sign in again". Over SSH, each signing command runs instead as a
// one-off scheduled task in the user's desktop session (/IT), and its exit code and output are returned as spawnSync's.
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";

export const overSsh = (env = process.env) => Boolean(env.SSH_CONNECTION || env.SSH_CLIENT || env.SSH_TTY);
const sleepSync = (ms) => { if (ms > 0) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); };
const ps = (text) => `'${String(text).replace(/'/g, "''")}'`;

// conhost --headless gives the task a console with no window. powershell.exe started directly is a console program: Windows
// (and Windows Terminal, when it is the default terminal) shows its window before -WindowStyle Hidden applies, one window
// per call on the user's desktop. Every console program the task starts inherits the headless console and shows nothing.
export const TASK_COMMAND = (script) => `conhost.exe --headless powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "${script}"`;

export function desktopSessionRun(cmd, args = [], opts = {}, { run = spawnSync, io = fs, node = process.execPath, tmp = os.tmpdir(), sleep = sleepSync, now = Date.now, pollMs = 500 } = {}) {
  const timeout = opts.timeout ?? 600000;
  const dir = io.mkdtempSync(path.join(tmp, "rk-desk-"));
  const task = `RightKit-Sign-${randomUUID()}`;
  const request = path.join(dir, "request.json");
  const out = path.join(dir, "result.json");
  const script = path.join(dir, "run.ps1");
  // The caller's environment changes (added or changed keys) travel to the task; SSH_* variables describe the SSH session and stay behind.
  const env = Object.fromEntries(Object.entries(opts.env ?? {}).filter(([key, value]) => !/^SSH_/i.test(key) && process.env[key] !== value));
  try {
    io.writeFileSync(request, JSON.stringify({ cmd, args, cwd: opts.cwd ?? null, env, timeout, out }));
    io.writeFileSync(script, `& ${ps(node)} ${ps(fileURLToPath(import.meta.url))} ${ps(request)}\n`);
    const schtasks = (taskArgs) => run("schtasks.exe", taskArgs, { encoding: "utf8", windowsHide: true, timeout: 60000 });
    const created = schtasks(["/create", "/tn", task, "/tr", TASK_COMMAND(script), "/sc", "once", "/st", "23:59", "/it", "/f"]);
    if (created.status !== 0) return { status: null, stdout: "", stderr: "", error: new Error(`schtasks /create failed (exit ${created.status ?? "unavailable"}): ${String(created.stderr || created.stdout || "").trim()}`) };
    const started = schtasks(["/run", "/tn", task]);
    if (started.status !== 0) return { status: null, stdout: "", stderr: "", error: new Error(`schtasks /run failed (exit ${started.status ?? "unavailable"}): ${String(started.stderr || started.stdout || "").trim()}`) };
    const deadline = now() + timeout + 30000;
    while (!io.existsSync(out)) {
      if (now() > deadline) {
        schtasks(["/end", "/tn", task]);
        const error = new Error("the desktop-session task gave no result: nobody may be signed in at the Windows desktop (signing needs that session)");
        error.code = "ETIMEDOUT";
        return { status: null, stdout: "", stderr: "", error };
      }
      sleep(pollMs);
    }
    const result = JSON.parse(io.readFileSync(out, "utf8"));
    return { status: result.status, signal: null, stdout: result.stdout ?? "", stderr: result.stderr ?? "", error: result.error ? Object.assign(new Error(result.error), { code: result.code }) : undefined };
  } finally {
    run("schtasks.exe", ["/delete", "/tn", task, "/f"], { encoding: "utf8", windowsHide: true, timeout: 60000 });
    io.rmSync(dir, { recursive: true, force: true });
  }
}

// The task side: run the one command with the caller's PATH, inside the desktop session, and write its result atomically.
export function runRequest(requestFile, { run = spawnSync, io = fs } = {}) {
  const req = JSON.parse(io.readFileSync(requestFile, "utf8"));
  const env = { ...process.env };
  for (const [key, value] of Object.entries(req.env ?? {})) {
    for (const existing of Object.keys(env)) if (existing.toLowerCase() === key.toLowerCase()) delete env[existing];
    env[key] = value;
  }
  let r;
  try { r = run(req.cmd, req.args, { env, cwd: req.cwd ?? undefined, encoding: "utf8", windowsHide: true, timeout: req.timeout, maxBuffer: 1 << 26 }); }
  catch (error) { r = { status: null, error }; }
  const partial = `${req.out}.part`;
  io.writeFileSync(partial, JSON.stringify({ status: r.status, stdout: r.stdout ?? "", stderr: r.stderr ?? "", ...(r.error ? { error: r.error.message, code: r.error.code } : {}) }));
  io.renameSync(partial, req.out);
}

if (invokedDirectly(import.meta.url)) runRequest(process.argv[2]);
