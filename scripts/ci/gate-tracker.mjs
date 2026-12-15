// Build the failure tracker: every recorded failure, the tests that replay it and each test's last real result.
// The ledger stays the only map from a numbered failure to its tests. This page reads it and adds what was
// measured. A row without a result says "not run": nothing here turns a citation into a pass.
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { engineCases, linuxJourneys, rightkitCases, root } from "./gate-regressions.mjs";

const page = "docs/gate-acceptance/tracker.html";
const HOSTS = ["linux", "windows", "macos"];
const esc = text => String(text).replace(/[&<>"]/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

// One test a row cites: where it lives, what key its result is filed under and which hosts run it.
function cited(kind, url, name, selected) {
  if (kind === "caught") return { kind: "fault", name, url, hosts: [] };
  if (kind === "RR" || kind === "RE") {
    const file = url.split("/blob/")[1].replace(/^[0-9a-f]{40}\//, "").replace(/#L\d+$/, "");
    const inner = file.split("/qualification-gate/src/")[1] ?? file.replace(/^qualification-gate\/src\//, "");
    const pkg = file.startsWith("testkit/") ? "testkit" : ["gate", ...inner.split("/").slice(0, -1)].join("/");
    const hosts = /_windows_test\.go$/.test(file) ? ["windows"] : /_unix_test\.go$/.test(file) ? ["linux", "macos"] : HOSTS;
    const key = pkg + ":" + name;
    return { kind: "engine", name, file, url, key, hosts, replayed: ["windows", "macos"].filter(h => selected[h].has(key)) };
  }
  const file = url.slice(6);
  if (name === "nativeJourney") return { kind: "packaged", name, file, key: file + ":" + name, hosts: ["windows", "macos"], replayed: ["windows", "macos"] };
  const names = name.includes("${host}") ? ["windows", "macos"].map(h => name.replace("${host}", h)) : [name];
  return names.map(title => ({ kind: "rightkit", name: title, file, key: file + ":" + title, hosts: ["linux"],
    replayed: selected.linux.has(file + ":" + title) || file.endsWith("/gate-harness-cleanup.test.mjs") ? ["linux"] : [] }));
}

// A test named in the data file, for a row the ledger gives no evidence column to (a set-aside row, an annex
// record): the same shape as a cited one. It is listed as a test only; nothing selects it for a replay.
export function named(t) {
  if (t.repo === "rustright") {
    const inner = t.file.replace(/^qualification-gate\/src\//, "");
    const pkg = t.file.startsWith("testkit/") ? "testkit" : ["gate", ...inner.split("/").slice(0, -1)].join("/");
    const hosts = /_windows_test\.go$/.test(t.file) ? ["windows"] : /_unix_test\.go$/.test(t.file) ? ["linux", "macos"] : HOSTS;
    return { kind: "engine", name: t.test, file: t.file, key: pkg + ":" + t.test, hosts, replayed: [], new: !!t.new, supporting: t.end_to_end === false };
  }
  if (t.test === "nativeJourney") return { kind: "packaged", name: t.test, file: t.file, key: t.file + ":" + t.test, hosts: ["windows", "macos"], replayed: [] };
  return { kind: "rightkit", name: t.test, file: t.file, key: t.file + ":" + t.test, hosts: ["linux"], replayed: [], new: !!t.new, supporting: t.end_to_end === false };
}

export function readLedger(text) {
  const selected = { linux: new Set([...rightkitCases(), ...linuxJourneys()]), windows: new Set(engineCases("win32")), macos: new Set(engineCases("darwin")) };
  return text.split(/\r?\n/).filter(line => line.startsWith("| L")).map(line => {
    const [, id, disposition, area, observation, requirement, proof] = line.split("|").map(s => s.trim());
    const tests = [...proof.matchAll(/ \[(RR|RE|RK|caught)\]\((\S+) "([^"]+)"\)/g)].flatMap(([, kind, url, name]) => cited(kind, url, name, selected));
    return { id, disposition, area, observation, requirement, level: proof.split(" ")[0], tests };
  });
}

// The last result of one test on one host: "pass", "fail", "none" (it does not run there) or "not run".
function result(test, host, results) {
  if (!test.hosts.includes(host)) return { state: "none" };
  const runs = results.filter(r => r.host === host && r.tests[test.key]);
  const last = runs.at(-1);
  return last ? { state: last.tests[test.key], where: last.where, link: last.link } : { state: "not run" };
}

function status(row, results) {
  // A failure that still happens is shown first, even on a row set aside as outside the gate.
  if (row.finding) return "fail";
  if (row.outside) return "na";
  const tests = row.tests.filter(t => t.kind !== "fault");
  if (!tests.length) return "none";
  const cells = tests.flatMap(t => HOSTS.map(h => result(t, h, results).state)).filter(s => s !== "none");
  if (cells.includes("fail")) return "fail";
  if (row.remaining) return "open";
  return cells.every(s => s === "pass") ? "pass" : "wait";
}

const LABEL = { none: "No test", fail: "Failing", open: "Tested in part", wait: "Tested, hosts pending", pass: "Passing", na: "Not a program fault" };
const MARK = { pass: "✓", fail: "✗", "not run": "○", none: "–" };

function testLine(test, results, faults) {
  if (test.kind === "fault") {
    const now = faults[test.name];
    return `<li class="fault"><span class="what">Injected fault</span> <code>${esc(test.name)}</code> <span class="note">caught in the recorded run of an older tree${now ? "; " + esc(now) : ""}</span></li>`;
  }
  // Say what kind of test it is: only a test that drives the real program end to end replays a failure.
  const depth = test.supporting ? "supporting check, not end to end"
    : test.kind === "engine" ? (test.file.includes("/e2e/") ? "end to end" : test.file.startsWith("testkit/") ? "journey" : "unit")
    : test.kind === "rightkit" ? (test.file.includes("/hosted/") ? "end to end" : test.file.endsWith(".rs") ? "Rust test" : "unit or policy check") : "";
  const where = { engine: "engine, " + depth, rightkit: "RightKit, " + depth, packaged: "packaged native job" }[test.kind];
  const cells = HOSTS.map(host => {
    const r = result(test, host, results);
    const title = r.state === "none" ? "does not run on " + host : host + ": " + r.state + (r.where ? " (" + r.where + ")" : "");
    return `<span class="cell ${r.state.replace(" ", "-")}" title="${esc(title)}">${host[0].toUpperCase()}${MARK[r.state]}</span>`;
  }).join("");
  const name = test.url ? `<a href="${esc(test.url)}">${esc(test.name)}</a>` : esc(test.name);
  return `<li><span class="cells">${cells}</span> <span class="tname">${name}</span> <span class="note">${where} · <code>${esc(test.file)}</code>${test.new ? " · new" : ""}</span></li>`;
}

function card(row, results, faults) {
  const state = status(row, results);
  const injected = (row.mutations ?? []).map(name => `<li class="fault"><span class="what">Injected fault</span> <code>${esc(name)}</code> <span class="note">${esc(faults[name] ?? "not run yet")}</span></li>`);
  const lines = [...row.tests.map(t => testLine(t, results, faults)), ...injected];
  const tests = lines.length ? `<ul class="tests">${lines.join("")}</ul>` : "";
  const extra = [
    row.requirement && `<p><b>A test must observe:</b> ${esc(row.requirement)}</p>`,
    row.same?.length && `<p><b>Same behaviour as:</b> ${row.same.map(id => `<a href="#${id}">${id}</a>`).join(", ")}</p>`,
    row.mechanism && `<p><b>What guards it today:</b> ${esc(row.mechanism)}</p>`,
    row.finding && `<p class="bad"><b>Still happens:</b> ${esc(row.finding)}</p>`,
    row.triage && `<p class="open"><b>Triage to settle:</b> ${esc(row.triage)}</p>`,
    row.remaining && `<p class="open"><b>Still not observed:</b> ${esc(row.remaining)}</p>`,
    row.native && `<p class="open"><b>Needs a real host:</b> ${esc(row.native)}</p>`,
    row.source && `<details><summary>The record, word for word${row.line ? " (SSOT line " + row.line + ")" : ""}</summary><p class="source">${esc(row.source)}</p></details>`,
  ].filter(Boolean).join("");
  return `<article id="${esc(row.id)}" class="card s-${state}" data-s="${state}"><header><span class="id">${esc(row.id)}</span><span class="tag">${esc(row.area)}</span>` +
    `<span class="chip">${LABEL[state]}</span></header><h3>${esc(row.title)}</h3>${row.detail ? `<p class="detail">${esc(row.detail)}</p>` : ""}${tests}${extra}</article>`;
}

export function build(ledgerText, data) {
  const { ssot = {}, rows = {}, annex = [], results = [], faults = {}, identity = {} } = data;
  const numbered = readLedger(ledgerText).map(row => {
    const more = rows[row.id] ?? {};
    const outside = more.kind ? more.kind !== "program" : row.level === "Excluded";
    for (const t of row.tests) if (more.new?.includes(t.name)) t.new = true;
    const have = new Set(row.tests.map(t => t.key));
    const tests = [...row.tests, ...(more.tests ?? []).map(named).filter(t => !have.has(t.key))];
    return { ...row, tests, title: row.observation, detail: more.one_line, outside, source: ssot[row.id]?.text, line: ssot[row.id]?.line,
      mechanism: outside ? more.mechanism : "", native: more.needs_native_host, finding: more.finding, mutations: more.mutations, triage: more.triage,
      remaining: more.remaining ?? (row.level === "Partial" ? "The ledger marks this evidence as partial; the unobserved part has not been written down yet." : "") };
  });
  const byId = new Map(numbered.map(row => [row.id, row]));
  const extra = annex.map(a => {
    const tests = [...(a.tests ?? []).map(named), ...(a.same_as ?? []).flatMap(id => byId.get(id)?.tests.filter(t => t.kind !== "fault") ?? [])];
    // An annex record nobody has classified yet is shown as a failure without a test, never as "not a program fault".
    const program = !a.kind || a.kind === "program";
    return { id: a.id, area: a.section, title: a.one_line || a.text, outside: !program, tests: [...new Map(tests.map(t => [t.key, t])).values()],
      same: a.same_as, mechanism: program ? "" : a.mechanism, remaining: program ? a.remaining : "", native: a.needs_native_host,
      finding: a.finding, mutations: a.mutations,
      source: a.text, line: a.line, requirement: "" };
  });
  const all = [...numbered, ...extra];
  const count = list => Object.fromEntries(Object.keys(LABEL).map(s => [s, list.filter(row => status(row, results) === s).length]));
  const [n, x] = [count(numbered), count(extra)];
  const tile = (s, value) => `<button class="tile s-${s}" data-f="${s}"><b>${value}</b><span>${LABEL[s]}</span></button>`;
  const hosted = h => results.some(r => r.host === h && r.hosted) ? "hosted results in" : "no hosted run yet";
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Failure tracker</title>
<style>
:root{--bg:#fbfaf8;--card:#fff;--ink:#1c1b19;--dim:#6b6860;--line:#e4e1da;--none:#b3261e;--fail:#b3261e;--open:#9a5b00;--wait:#2e5c8a;--pass:#1e6b3a;--na:#6b6860}
@media(prefers-color-scheme:dark){:root{--bg:#161512;--card:#1f1e1b;--ink:#ecebe6;--dim:#a19e95;--line:#33312c;--none:#ff8a80;--fail:#ff8a80;--open:#f0b866;--wait:#8ab8e6;--pass:#7fd49b;--na:#a19e95}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.45 system-ui,-apple-system,"Segoe UI",sans-serif}
.wrap{max-width:860px;margin:0 auto;padding:16px}h1{font-size:22px;margin:8px 0 4px;text-wrap:balance}h2{font-size:17px;margin:28px 0 10px}
.sub{color:var(--dim);margin:0 0 14px}.tiles{display:grid;grid-template-columns:repeat(3,1fr);gap:8px}
.tile{background:var(--card);border:1px solid var(--line);border-left:4px solid var(--c);border-radius:8px;padding:8px 10px;text-align:left;color:inherit;font:inherit;cursor:pointer}
.tile b{display:block;font-size:22px;font-variant-numeric:tabular-nums}.tile span{color:var(--dim);font-size:13px}.tile.on{outline:2px solid var(--c)}
.s-none{--c:var(--none)}.s-fail{--c:var(--fail)}.s-open{--c:var(--open)}.s-wait{--c:var(--wait)}.s-pass{--c:var(--pass)}.s-na{--c:var(--na)}
.bar{position:sticky;top:0;background:var(--bg);padding:10px 0;display:flex;gap:8px;z-index:2}
.bar input{flex:1;min-width:0;padding:9px 10px;border:1px solid var(--line);border-radius:8px;background:var(--card);color:inherit;font:inherit}
.bar button{padding:9px 12px;border:1px solid var(--line);border-radius:8px;background:var(--card);color:inherit;font:inherit;cursor:pointer}
.key{color:var(--dim);font-size:13px;margin:10px 0}.key code,.note code{font-size:12px}
.card{background:var(--card);border:1px solid var(--line);border-left:4px solid var(--c);border-radius:8px;padding:10px 12px;margin:8px 0;overflow-wrap:anywhere;scroll-margin-top:64px}
.card header{display:flex;gap:8px;align-items:center;flex-wrap:wrap}.id{font-weight:700;font-variant-numeric:tabular-nums}
.tag{color:var(--dim);font-size:12px}.chip{margin-left:auto;font-size:12px;font-weight:600;color:var(--c)}
.card h3{font-size:15px;margin:6px 0 2px;font-weight:600}.card p{margin:6px 0}.detail{color:var(--dim)}
.tests{list-style:none;padding:0;margin:8px 0}.tests li{padding:6px 0;border-top:1px solid var(--line)}
.cells{white-space:nowrap;font:12px ui-monospace,Menlo,Consolas,monospace}.cell{display:inline-block;padding:1px 4px;border-radius:4px;margin-right:3px;border:1px solid var(--line)}
.cell.pass{color:var(--pass);border-color:var(--pass)}.cell.fail{color:var(--fail);border-color:var(--fail)}.cell.not-run{color:var(--wait)}.cell.none{color:var(--dim);opacity:.5}
.tname{font-weight:600}.note{color:var(--dim);font-size:13px}.what{font-size:12px;color:var(--dim)}p.open{color:var(--open)}p.bad{color:var(--fail)}
details summary{cursor:pointer;color:var(--dim);font-size:13px}.source{color:var(--dim);font-size:13px;white-space:pre-wrap}
a{color:inherit}.hide{display:none}
</style></head><body><div class="wrap">
<h1>Every recorded failure and the test that replays it</h1>
<p class="sub">${numbered.length} numbered failures and ${extra.length} annex records. ${esc(identity.note ?? "")}</p>
<div class="tiles">${["none", "fail", "open", "wait", "pass", "na"].map(s => tile(s, n[s] + x[s])).join("")}</div>
<p class="key">Numbered: ${Object.keys(LABEL).map(s => n[s] + " " + LABEL[s].toLowerCase()).join(", ")}.<br>Annex: ${Object.keys(LABEL).map(s => x[s] + " " + LABEL[s].toLowerCase()).join(", ")}.</p>
<p class="key">Each test shows three hosts: <b>L</b> Linux, <b>W</b> Windows, <b>M</b> macOS. ✓ passed, ✗ failed, ○ not run yet, – does not run there.
Linux: ${hosted("linux")}. Windows: ${hosted("windows")}. macOS: ${hosted("macos")}. A test that has not run on its host proves nothing yet.</p>
<div class="bar"><input id="q" type="search" placeholder="Search: L42, lock, publish…" aria-label="Search"><button id="all">All</button></div>
<h2>Numbered failures, L0 to L${numbered.length - 1}</h2>
${numbered.map(row => card(row, results, faults)).join("\n")}
<h2>Annex records</h2>
${extra.map(row => card(row, results, faults)).join("\n")}
</div><script>
const cards=[...document.querySelectorAll(".card")],tiles=[...document.querySelectorAll(".tile")],q=document.getElementById("q");let f="";
function show(){const t=q.value.trim().toLowerCase();for(const c of cards)c.classList.toggle("hide",(f&&c.dataset.s!==f)||(t&&!c.textContent.toLowerCase().includes(t)));for(const b of tiles)b.classList.toggle("on",b.dataset.f===f)}
for(const b of tiles)b.onclick=()=>{f=f===b.dataset.f?"":b.dataset.f;show()};document.getElementById("all").onclick=()=>{f="";q.value="";show()};q.oninput=show;
</script></body></html>
`;
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(root, "scripts/ci/gate-tracker.mjs")) {
  const html = build(readFileSync(resolve(root, "docs/gate-acceptance/README.md"), "utf8"),
    JSON.parse(readFileSync(resolve(root, "docs/gate-acceptance/tracker-data.json"), "utf8")));
  if (process.argv[2] === "--check") {
    if (readFileSync(resolve(root, page), "utf8") !== html) throw new Error(page + " is stale: run node scripts/ci/gate-tracker.mjs");
  } else writeFileSync(resolve(root, page), html);
}
