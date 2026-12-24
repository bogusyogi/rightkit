import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawnSync } from "./background-process.mjs";
import { checkServerScriptValues, writeServerScripts } from "./server-scripts.mjs";

const RELAY = Object.freeze({
  unit: "relay.service",
  configDir: "/etc/relay",
  allowList: "/etc/mesh/allowed-endpoints",
  grants: "/var/lib/admit/grants",
  revokeStateDir: "/var/lib/revoke",
  cutoffStateDir: "/var/lib/cutoff",
  name: "tool",
  product: "Tool",
  issue: "owner/tool#1",
  host: "relay.example.com",
  httpsPort: "9443",
  quicPort: "9842",
  callbackPort: "9081",
  relayUser: "relayer",
  mailboxUser: "mailbox",
  admitGroup: "admit",
  siteUser: "web",
  binDir: "/opt/mesh/bin",
  nginxConf: "/srv/nginx/conf.d/relay.conf",
  nginxCerts: "/srv/nginx/certs/relay",
  webroot: "/srv/nginx/webroot",
  nginxReload: "/usr/local/sbin/nginx-reload",
  container: "nginx-front",
  hiddenPaths: "-/srv -/root",
  blockedService: "database",
  blockedPort: "5432",
  sites: ["one.example.com", "two.example.com"],
  admissionHint: "switch admission first",
  mailboxCommand: "tool settings set mailbox",
});

const ENGINE = Object.freeze({
  name: "tool",
  product: "Tool",
  vendor: "Vendor",
  issue: "owner/tool#2",
  siteUser: "web",
  relayHost: "relay.example.com",
  hiddenPaths: "-/srv -/root",
  blockedPaths: "/srv /root",
  blockedNote: "the sites or root",
  sandboxPaths: "/home /srv",
  blockedService: "database",
  blockedPort: "5432",
  sites: ["one.example.com"],
  sitesNote: "sites",
});

const onWindows = { skip: process.platform === "win32" && "the scripts run on a Linux host" };
// GNU cp and sed options.
const linuxOnly = { skip: process.platform !== "linux" && "uses GNU cp and sed" };

function scratch(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-server-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

function render(t, set, values) {
  const out = scratch(t);
  const files = writeServerScripts({ set, values, out });
  return { out, files, text: (name) => fs.readFileSync(path.join(out, name), "utf8") };
}

function bash(script, env = {}) {
  return spawnSync("bash", ["-c", script], { env: { PATH: process.env.PATH, ...env }, encoding: "utf8" });
}

// The lines of `text` from the one that starts with `first` to the one that starts with `last`, both kept.
function lines(text, first, last) {
  const all = text.split("\n");
  const from = all.findIndex((line) => line.startsWith(first));
  const to = all.findIndex((line, index) => index >= from && line.startsWith(last));
  assert.ok(from >= 0 && to >= from, `${first} .. ${last}`);
  return all.slice(from, to + 1).join("\n");
}

test("both sets carry the app's values and leave no token", (t) => {
  for (const [set, values] of [["relay", RELAY], ["engine", ENGINE]]) {
    const rendered = render(t, set, values);
    for (const file of rendered.files) assert.doesNotMatch(fs.readFileSync(file, "utf8"), /@[A-Z_]+@/, file);
  }
  const harden = render(t, "relay", RELAY).text("harden-live-relay.sh");
  assert.match(harden, /https:\/\/one\.example\.com\/ \|\|/);
  assert.match(harden, /https:\/\/two\.example\.com\/ \|\|/);
});

test("every rendered script parses", onWindows, (t) => {
  for (const [set, values] of [["relay", RELAY], ["engine", ENGINE]]) {
    for (const file of render(t, set, values).files) {
      const result = spawnSync("bash", ["-n", file], { encoding: "utf8" });
      assert.equal(result.status, 0, `${file}: ${result.stderr}`);
    }
  }
});

test("root and unsafe text are refused", () => {
  for (const key of ["relayUser", "mailboxUser", "admitGroup", "siteUser"]) {
    assert.throws(() => checkServerScriptValues("relay", { ...RELAY, [key]: "root" }), new RegExp(key));
  }
  assert.throws(() => checkServerScriptValues("relay", { ...RELAY, container: "a; id" }), /container/);
  assert.throws(() => checkServerScriptValues("relay", { ...RELAY, admissionHint: "$(id)" }), /admissionHint/);
});

test("the certificate is installed only after its checks, renewal enabled only after it is served", (t) => {
  const rendered = render(t, "relay", RELAY);
  const deploy = rendered.text("relay-cert-deploy.sh");
  assert.ok(deploy.indexOf("do not match") < deploy.indexOf("\ninstall "));
  const harden = rendered.text("harden-live-relay.sh");
  assert.ok(harden.indexOf("PHASE=preflight") < harden.indexOf('say "backup:'));
  assert.ok(harden.indexOf('say "backup:') < harden.indexOf("PHASE=apply"));
  assert.ok(harden.indexOf('die "nginx does not serve') < harden.indexOf('systemctl enable --now "$RENEWAL"'));
});

test("a certificate that is not the relay's is refused before anything is read", onWindows, (t) => {
  const { out } = render(t, "relay", RELAY);
  const result = spawnSync("sh", [path.join(out, "relay-cert-deploy.sh")], { env: { PATH: process.env.PATH, RENEWED_LINEAGE: out }, encoding: "utf8" });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /is not the relay's certificate/);
});

test("a certificate for another name, ending today or with another key is refused", onWindows, (t) => {
  const checks = lines(render(t, "relay", RELAY).text("relay-cert-deploy.sh"), 'openssl x509 -in "$SRC/fullchain.pem" -noout -checkhost', '[ "$(openssl x509 -in "$SRC/fullchain.pem" -noout -pubkey)"');
  const certificate = (name, days) => {
    const dir = scratch(t);
    const made = spawnSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", `/CN=${name}`, "-addext", `subjectAltName=DNS:${name}`,
      "-days", String(days), "-keyout", path.join(dir, "privkey.pem"), "-out", path.join(dir, "fullchain.pem")], { encoding: "utf8" });
    assert.equal(made.status, 0, made.stderr);
    return dir;
  };
  const check = (dir) => bash(`set -eu\nNAME=${RELAY.host}\ndie() { echo "$*" >&2; exit 1; }\n${checks}`, { SRC: dir });
  const good = certificate(RELAY.host, 30);
  assert.equal(check(good).status, 0, check(good).stderr);
  assert.match(check(certificate("other.example.com", 30)).stderr, /does not name/);
  assert.match(check(certificate(RELAY.host, 1)).stderr, /ends within a day/);
  fs.copyFileSync(path.join(certificate(RELAY.host, 30), "privkey.pem"), path.join(good, "privkey.pem"));
  assert.match(check(good).stderr, /do not match/);
});

test("the mailbox reads the endpoint list from the relay's allowlist only", onWindows, (t) => {
  const script = lines(render(t, "relay", RELAY).text("mailbox-setup.sh"), "  ids=$(awk", "  ids=$(awk");
  const dir = scratch(t);
  const conf = path.join(dir, "relay.toml");
  const [a, b, c, d] = ["A", "b", "c", "d"].map((letter) => letter.repeat(64));
  fs.writeFileSync(conf, `key = "${d}"\naccess = { allowlist = [\n  "${a}", # "${c}"\n  "${b}",\n] }\nother = "${d}"\n`);
  const result = bash(`${script}\nprintf '%s\\n' "$ids"`, { CONF: conf });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split("\n"), [a.toLowerCase(), b]);
});

test("the mailbox is added to the allowlist once and to the endpoint list once", linuxOnly, (t) => {
  const script = lines(render(t, "relay", RELAY).text("mailbox-setup.sh"), "if grep -Eq '^access = \\{ allowlist", "  mv -f");
  const dir = scratch(t);
  const conf = path.join(dir, "relay.toml");
  const list = path.join(dir, "allowed");
  const id = "e".repeat(64);
  fs.writeFileSync(conf, `access = { allowlist = ["${"a".repeat(64)}"] }\n`);
  fs.writeFileSync(list, `${"a".repeat(64)}\n`);
  for (let round = 0; round < 2; round += 1) {
    const result = bash(`fail() { echo "$*" >&2; exit 1; }\n${script}\nfi`, { CONF: conf, LIST: list, MAILBOX_ID: id });
    assert.equal(result.status, 0, result.stderr);
  }
  assert.equal(fs.readFileSync(conf, "utf8").split(id).length, 2);
  assert.equal(fs.readFileSync(list, "utf8").split(id).length, 2);
});

test("a restore puts a saved file back, removes a new one and leaves the rest", linuxOnly, (t) => {
  const put = lines(render(t, "relay", RELAY).text("harden-live-relay.sh"), "put_back() {", "}");
  const dir = scratch(t);
  const [backup, saved, added, other] = ["backup", "saved", "added", "other"].map((name) => path.join(dir, name));
  fs.mkdirSync(path.join(backup, "files", dir), { recursive: true });
  fs.writeFileSync(path.join(backup, "files", saved), "before");
  fs.writeFileSync(path.join(backup, "absent"), `${added}\n`);
  for (const file of [saved, added, other]) fs.writeFileSync(file, "after");
  const result = bash(`${put}\nfor f in "$SAVED" "$ADDED" "$OTHER"; do put_back "$f"; done`, { BACKUP: backup, NGINX_CONF: "none", SAVED: saved, ADDED: added, OTHER: other });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(fs.readFileSync(saved, "utf8"), "before");
  assert.equal(fs.existsSync(added), false);
  assert.equal(fs.readFileSync(other, "utf8"), "after");
});
