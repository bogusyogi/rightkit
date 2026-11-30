import fs from "node:fs";
import { createHash } from "node:crypto";
import { serveRequest } from "./gate-serve.mjs";

const sha256 = (value) => createHash("sha256").update(value).digest("hex");
export const LARGE_FILE_BYTES = 4 * 1024 * 1024;

export function fileMark(file, { read = (f) => fs.readFileSync(f), stat = (f) => fs.statSync(f) } = {}) {
  try {
    const st = stat(file);
    if (!st.isFile()) return [file, `unreadable:not-a-file`];
    if (st.size > LARGE_FILE_BYTES) return [file, `stat:${st.size}:${Math.trunc(st.mtimeMs)}`];
    return [file, `sha256:${sha256(read(file))}`];
  } catch (error) { return [file, error?.code === "ENOENT" || error?.code === "ENOTDIR" ? "absent" : `unreadable:${error?.code ?? "unknown"}`]; }
}

export function fileMarks(files, io = {}) {
  return [...new Set(files.filter((f) => typeof f === "string" && f))].map((f) => fileMark(f, io));
}

export const answerKey = (parts) => sha256(JSON.stringify(parts));

export function recallAnswer(key, { env = process.env, ask = serveRequest, read, stat } = {}) {
  let reply = null;
  try { reply = ask({ op: "answer-get", key }, { env }); } catch { reply = null; }
  if (!reply || typeof reply.value !== "string") return null;
  let doc;
  try { doc = JSON.parse(reply.value); } catch { return null; }
  if (!doc || typeof doc.answer !== "string" || !Array.isArray(doc.files)) return null;
  const io = { ...(read ? { read } : {}), ...(stat ? { stat } : {}) };
  for (const mark of doc.files) {
    if (!Array.isArray(mark) || typeof mark[0] !== "string" || typeof mark[1] !== "string") return null;
    if (mark[1].startsWith("unreadable:")) return null;
    if (fileMark(mark[0], io)[1] !== mark[1]) return null;
  }
  return doc.answer;
}

export function rememberAnswer(key, answer, marks, { env = process.env, ask = serveRequest } = {}) {
  if (typeof answer !== "string" || !Array.isArray(marks)) return;
  if (marks.some((m) => !Array.isArray(m) || typeof m[1] !== "string" || m[1].startsWith("unreadable:"))) return;
  try { ask({ op: "answer-put", key, value: JSON.stringify({ answer, files: marks }) }, { env }); } catch {  }
}
