export function packageNameOf(id) {
  const text = String(id ?? "");
  const hash = text.lastIndexOf("#");
  if (/^[a-z]+\+/.test(text) && hash >= 0) {
    const tail = text.slice(hash + 1);
    const at = tail.lastIndexOf("@");
    if (at > 0) return tail.slice(0, at);
    const base = text.slice(0, hash).replace(/[?].*$/, "").replace(/\/+$/, "");
    return base.slice(base.lastIndexOf("/") + 1);
  }
  const space = text.indexOf(" ");
  return space > 0 ? text.slice(0, space) : text;
}

export function tripleOfArtifact(filenames, targets, host) {
  for (const file of Array.isArray(filenames) ? filenames : []) {
    const parts = String(file).split(/[\\/]+/);
    for (const t of targets) if (parts.includes(t)) return t;
  }
  return host;
}

const STDERR_FAILURES = [
  /failed to run custom build command for `([^`\s]+)(?: v[^`]*)?`/g,
  /could not compile `([^`\s]+)`/g,
  /could not document `([^`\s]+)`/g,
];

export function readCargoStream({ stdout = "", stderr = "", targets = [], host = null } = {}) {
  const out = { finished: false, success: null, records: 0, malformed: 0, errors: {}, artifacts: {}, named: new Set() };
  const fail = (name, rendered) => {
    const e = (out.errors[name] ??= { count: 0, rendered: [] });
    e.count += 1;
    if (rendered && e.rendered.length < 4) e.rendered.push(String(rendered).trimEnd().slice(0, 700));
  };
  for (const raw of String(stdout).split(/\r?\n/)) {
    const line = raw.trim();
    if (!line.startsWith("{")) continue;
    let v;
    try { v = JSON.parse(line); } catch { out.malformed += 1; continue; }
    if (!v || typeof v.reason !== "string") continue;
    out.records += 1;
    if (v.reason === "build-finished") { out.finished = true; out.success = v.success === true; continue; }
    if (v.reason === "compiler-message") {
      if (v.message?.level === "error") fail(packageNameOf(v.package_id), v.message.rendered ?? v.message.message);
      continue;
    }
    if (v.reason === "compiler-artifact") {
      const kinds = Array.isArray(v.target?.kind) ? v.target.kind : [];
      if (kinds.includes("custom-build")) continue;
      const name = packageNameOf(v.package_id);
      const triple = tripleOfArtifact(v.filenames, targets, host);
      const per = (out.artifacts[name] ??= {});
      per[triple] = (per[triple] ?? 0) + 1;
    }
  }
  for (const pattern of STDERR_FAILURES) {
    for (const m of String(stderr).matchAll(pattern)) { out.named.add(m[1]); if (!out.errors[m[1]]) fail(m[1], m[0]); }
  }
  return out;
}

export function crateResults({ crates, stdout, stderr, exit = null, refusal = null, host = null }) {
  const targets = [...new Set(crates.flatMap((c) => c.targets))];
  if (refusal) return crates.map((c) => ({ crate: c.name, result: "unknown", detail: refusal }));
  const s = readCargoStream({ stdout, stderr, targets, host });
  if (!s.finished) {
    const why = s.records ? "Cargo's output ended without a build-finished record (cut short)" : "the call produced no Cargo JSON";
    return crates.map((c) => (s.errors[c.name] ? { crate: c.name, result: "failed", detail: s.errors[c.name].rendered.join(" | ") } : { crate: c.name, result: "unknown", detail: why }));
  }
  const failedNames = Object.keys(s.errors);
  return crates.map((c) => {
    const err = s.errors[c.name];
    if (err) return { crate: c.name, result: "failed", detail: `${err.count} error(s): ${err.rendered.join(" | ")}` };
    const missing = c.targets.filter((t) => !(s.artifacts[c.name]?.[t] > 0));
    if (missing.length === 0) {
      return { crate: c.name, result: "passed", detail: "" };
    }
    const because = failedNames.length ? `failed in this call: ${failedNames.slice(0, 6).join(", ")}${failedNames.length > 6 ? ", ..." : ""}` : s.success === false || (exit !== null && exit !== 0) ? "the call failed with no error attributed to a crate (see its output)" : "Cargo reported success but no artifact for it";
    return { crate: c.name, result: "not-built", detail: `no artifact for ${missing.join(", ")}; ${because}` };
  });
}

export function combineResults(perCall) {
  const order = ["failed", "not-built", "unknown"];
  for (const word of order) {
    const hit = perCall.find((r) => r.result === word);
    if (hit) return { result: word, detail: hit.detail };
  }
  return perCall.length ? { result: "passed", detail: "" } : { result: "unknown", detail: "no call named this crate" };
}
