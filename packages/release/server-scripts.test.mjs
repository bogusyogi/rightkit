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
  nginxDir: "/srv/nginx",
  nginxConf: "conf.d/relay.conf",
  nginxCerts: "certs/relay",
  webroot: "challenge",
  nginxReload: "/usr/local/sbin/nginx-reload",
  container: "nginx-front",
  hiddenPaths: "-/srv -/root",
  blockedService: "database",
  blockedPort: "5432",
  sites: ["one.example.com", "two.example.com"],
  admissionHint: "switch admission first",
  mailboxCommand: "tool settings set mailbox",
  vendor: "Vendor",
  relayIssue: "owner/tool#3",
  admissionIssue: "owner/tool#4",
  admitUser: "admitter",
  nginxUpstream: "10.0.0.1",
  nginxCertMount: "/etc/certs/relay",
  nginxChallengeMount: "/var/www/challenge",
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
      if (!file.endsWith(".sh")) continue;
      const result = spawnSync("bash", ["-n", file], { encoding: "utf8" });
      assert.equal(result.status, 0, `${file}: ${result.stderr}`);
    }
  }
});

test("root and unsafe text are refused", () => {
  for (const key of ["name", "relayUser", "mailboxUser", "admitGroup", "admitUser", "siteUser"]) {
    assert.throws(() => checkServerScriptValues("relay", { ...RELAY, [key]: "root" }), new RegExp(key));
  }
  assert.throws(() => checkServerScriptValues("relay", { ...RELAY, container: "a; id" }), /container/);
  assert.throws(() => checkServerScriptValues("relay", { ...RELAY, admissionHint: "$(id)" }), /admissionHint/);
  for (const key of ["nginxConf", "nginxCerts", "webroot"]) {
    for (const path of ["/etc/passwd", "../up", "a/../b"]) assert.throws(() => checkServerScriptValues("relay", { ...RELAY, [key]: path }), new RegExp(key));
  }
});

test("the nginx paths sit under the one folder and the mailbox names the unit without its suffix", (t) => {
  const rendered = render(t, "relay", RELAY);
  const harden = rendered.text("harden-live-relay.sh");
  assert.match(harden, /^NGINX=\/srv\/nginx\nNGINX_CONF=\$NGINX\/conf\.d\/relay\.conf\nNGINX_CERTS=\$NGINX\/certs\/relay$/m);
  assert.match(harden, /"\$NGINX\/conf\.d" "\$NGINX\/challenge"/);
  assert.match(harden, /-w "\$NGINX\/challenge" /);
  assert.match(rendered.text("relay-cert-deploy.sh"), /^NGINX_DIR=\/srv\/nginx\/certs\/relay$/m);
  const mailbox = rendered.text("mailbox-setup.sh");
  assert.match(mailbox, /^systemctl restart relay$/m);
  assert.match(mailbox, /relay\.service\.d\/10-tool-hardening\.conf/);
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

// relay-revoke reads two files and keeps what it saw; it calls systemctl only to restart.
function revoke(t) {
  const root = scratch(t);
  const paths = { allowList: path.join(root, "allowed"), grants: path.join(root, "grants"), revokeStateDir: path.join(root, "state") };
  fs.mkdirSync(paths.revokeStateDir);
  const script = path.join(render(t, "relay", { ...RELAY, ...paths }).out, "relay-revoke.sh");
  const state = (name) => path.join(paths.revokeStateDir, name);
  const run = (list, grants) => {
    fs.writeFileSync(paths.allowList, list);
    fs.writeFileSync(paths.grants, grants);
    return spawnSync("sh", [script], { env: { PATH: process.env.PATH }, encoding: "utf8" });
  };
  const seen = () => fs.readFileSync(state("seen"), "utf8");
  return { run, seen, state };
}
const KEPT = "a".repeat(64);
const GONE = "b".repeat(64);
const GUEST = "c".repeat(64);

test("a removed endpoint waits out the restart gap and stays pending", linuxOnly, (t) => {
  const { run, seen, state } = revoke(t);
  assert.equal(run(`${KEPT}\n${GONE}\n`, "").status, 0);
  const before = seen();
  fs.writeFileSync(state("restarted"), `${Math.floor(Date.now() / 1000)}\n`);
  const result = run(`${KEPT}\n`, "");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /1 removed, waiting/);
  assert.equal(seen(), before);
});

test("a guest link that ends restarts nothing, and a bad line decides nothing", linuxOnly, (t) => {
  const { run, seen } = revoke(t);
  assert.equal(run(`${KEPT}\n`, `${GUEST} ${Date.now() + 60000}\n`).status, 0);
  const ended = run(`${KEPT}\n`, "");
  assert.equal(ended.status, 0, ended.stderr);
  assert.equal(ended.stdout, "");
  assert.ok(!seen().includes(GUEST));
  const before = seen();
  const bad = run("not an id\n", "");
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /nothing decided/);
  assert.equal(seen(), before);
});

test("the byte cutoff starts a month from zero and reads nothing while switched off", linuxOnly, (t) => {
  const root = scratch(t);
  const values = { ...RELAY, configDir: root, cutoffStateDir: path.join(root, "state") };
  const script = path.join(render(t, "relay", values).out, "relay-cutoff.sh");
  const run = () => spawnSync("sh", [script], { env: { PATH: process.env.PATH }, encoding: "utf8" });
  assert.equal(run().status, 0);
  const carry = fs.readFileSync(path.join(root, "state", "carry"), "utf8");
  assert.match(carry, /^\d{4}-\d{2} 0 0\n$/);
  fs.writeFileSync(path.join(root, "relay-disabled"), "");
  assert.equal(run().status, 0);
  assert.equal(fs.readFileSync(path.join(root, "state", "carry"), "utf8"), carry);
  const text = fs.readFileSync(script, "utf8");
  assert.ok(text.indexOf('touch "$FLAG"') < text.indexOf('systemctl stop "$UNIT"'));
});

test("newer state is never overwritten, and old state goes only after the copy is proven", linuxOnly, (t) => {
  const user = render(t, "engine", ENGINE).text("tool-user.sh");
  const move = lines(user, 'if [[ -f "$NEW_HOME/.chat-state-separated" && -d "$NEW_STATE" ]]; then', "fi");
  const root = scratch(t);
  const [OLD_STATE, NEW_STATE] = ["old", "new"].map((name) => path.join(root, name));
  for (const dir of [OLD_STATE, NEW_STATE]) {
    fs.mkdirSync(dir);
    fs.writeFileSync(path.join(dir, "device.key"), dir);
  }
  const result = bash(`set -euo pipefail\n${move}`, { OLD_STATE, NEW_STATE, NEW_HOME: root });
  assert.equal(result.status, 1);
  assert.match(result.stdout, /Refusing to merge or overwrite/);
  for (const dir of [OLD_STATE, NEW_STATE]) assert.equal(fs.readFileSync(path.join(dir, "device.key"), "utf8"), dir);
  const order = ['cp -a "$OLD_STATE" "$BACKUP/state"', 'tar -C "$NEW_STATE" -xf -', "diff -rq", 'rm -rf --one-file-system "$OLD_STATE"'].map((step) => move.indexOf(step));
  assert.ok(order.every((at, index) => at >= 0 && (index === 0 || at > order[index - 1])), String(order));
});

test("only a device id may be set to allow, checked before anything changes and confirmed after", onWindows, (t) => {
  const inbox = render(t, "engine", ENGINE).text("tool-inbox.sh");
  const check = lines(inbox, "for id in $ALLOW; do", "done");
  const bad = bash(`die() { echo "$*" >&2; exit 1; }\n${check}`, { ALLOW: "dev_zz" });
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /is not a device id/);
  assert.equal(bash(`die() { exit 1; }\n${check}`, { ALLOW: `dev_${"0".repeat(32)}` }).status, 0);
  const order = ["is not a device id", "is not a paired device here", 'install -d -m 0750', "share trust set", "was not recorded as allow"].map((step) => inbox.indexOf(step));
  assert.ok(order.every((at, index) => at >= 0 && (index === 0 || at > order[index - 1])), String(order));
});

test("an api key is read only from a private file and is never written into the unit", linuxOnly, (t) => {
  const alwaysOn = render(t, "engine", ENGINE).text("tool-always-on.sh");
  const route = lines(alwaysOn, 'case "$ROUTE" in', "esac");
  const key = path.join(scratch(t), "key");
  fs.writeFileSync(key, "secret");
  fs.chmodSync(key, 0o644);
  const run = (env) => bash(`set -eu\ndie() { echo "$*" >&2; exit 1; }\n${route}`, env);
  assert.match(run({ ROUTE: "cloud" }).stderr, /ROUTE is plan, api-key or local/);
  assert.match(run({ ROUTE: "api-key", CRED_FILE: "", CRED_NAME: "tool-key" }).stderr, /needs CRED_FILE/);
  assert.match(run({ ROUTE: "api-key", CRED_FILE: key, CRED_NAME: "tool-key" }).stderr, /mode 400 or 600/);
  assert.match(route, /ROUTE_LINE="LoadCredentialEncrypted=\$CRED_NAME:\/etc\/tool\/credentials\/\$CRED_NAME\.cred"/);
});

test("the units, the limits and the admission config keep their rules", (t) => {
  const rendered = render(t, "relay", RELAY);
  const has = (file, ...rules) => {
    const all = rendered.text(file).split("\n").map((line) => line.trim());
    for (const rule of rules) assert.ok(all.includes(rule), `${file}: ${rule}`);
  };
  has("relay.toml.example", 'access = { http = { url = "http://127.0.0.1:9081/admit" } }', "accept_conn_limit = 50.0", "accept_conn_burst = 200", 'metrics_bind_addr = "127.0.0.1:9090"       # never public');
  has("relay.nginx.conf", "limit_req_zone $binary_remote_addr zone=relay_req:10m rate=30r/m;", "limit_conn relay_conn 32;", "limit_req zone=relay_req burst=60 nodelay;");
  has("rightkit-mesh-admission.service", "User=admitter", "IPAddressDeny=any", "IPAddressAllow=localhost", "ProtectSystem=strict", "NoNewPrivileges=true", "RestrictAddressFamilies=AF_INET AF_INET6");
  has("rightkit-mesh-mailbox.service", "--allow-file /etc/mesh/allowed-endpoints \\", "--ttl-days 7 \\", "--queue-mb 50 \\", "--global-mb 2048", "UMask=0077", "ProtectSystem=strict");
  has("iroh-relay.service", "User=relayer", "NoNewPrivileges=yes", "ProtectSystem=strict", "ReadOnlyPaths=/etc/relay");
  has("relay-revoke.path", "PathChanged=/etc/mesh/allowed-endpoints", "PathChanged=/var/lib/admit/grants");
  has("relay-revoke.service", "StateDirectory=revoke", "StateDirectoryMode=0700");
  has("relay-revoke.timer", "OnUnitActiveSec=1min");
  has("relay-cutoff.timer", "OnUnitActiveSec=5min");
});

test("a new box gets its token, users, permissions and admission unit before the callback is probed", (t) => {
  const setup = render(t, "relay", RELAY).text("admission-setup.sh");
  const order = [
    "admission binary checksum differs",
    "groupadd --system admit",
    "useradd --system --user-group --no-create-home --shell /usr/sbin/nologin -G admit admitter",
    'install -d -o tool -g admit -m 2750 "$GRANTS_DIR"',
    "( umask 077; printf 'IROH_RELAY_HTTP_BEARER_TOKEN=",
    'chown root:root "$ENVF"; chmod 0600 "$ENVF"',
    'install -d -o root -g admit -m 0750 "$(dirname "$LIST")"',
    'chmod 0644 "$LIST.new"',
    "the box's own id is not in",
    "UMask=0027",
    'install -m 0644 "$KIT/rightkit-mesh-admission.service" "$ADMIT_UNIT"',
    "systemctl enable --now rightkit-mesh-admission.service",
    "not tool:admit 640",
    "admission refuses allowlisted",
    "admission admits a random id",
    "admission ignores the token",
  ].map((step) => setup.indexOf(step));
  assert.ok(order.every((at, index) => at >= 0 && (index === 0 || at > order[index - 1])), String(order));
  assert.match(setup, /^Environment=TOOL_RELAY_ADMIT_FILE=\$GRANTS$/m);
});
test("the engine script acts on the old account's state only as that account", (t) => {
  const user = render(t, "engine", ENGINE).text("tool-user.sh");
  assert.ok(user.indexOf('require_own_path "$OLD_USER" "$OLD_STATE"') < user.indexOf('cp -a "$OLD_STATE"'));
  // Whatever would stop the move is found while the services still run.
  for (const check of ['require_own_path "$OLD_USER" "$OLD_STATE"', 'find "$OLD_STATE"']) {
    assert.ok(user.indexOf(check) > 0 && user.indexOf(check) < user.indexOf("disable --now"), check);
  }
  const asRoot = user.split(/\n|\||;|\bthen\b/).map((line) => line.trim()).filter((line) => /^(rm|cp|chown|chmod|install|rsync|tar) .*\$OLD_STATE/.test(line));
  // Only the backup, which reads into a folder of root's own.
  assert.deepEqual(asRoot, ['cp -a "$OLD_STATE" "$BACKUP/state"']);
});
test("a link or another account's folder on the way to the old state stops the engine script", linuxOnly, (t) => {
  const user = render(t, "engine", ENGINE).text("tool-user.sh");
  const check = user.slice(user.indexOf("require_own_path() {"), user.indexOf('require_own_path "$OLD_USER" "$OLD_STATE"'));
  const home = scratch(t);
  const me = os.userInfo().username;
  const run = (target, owner = me) => bash(`set -eu\ngetent() { echo "x:x:0:0::${home}:/bin/sh"; }\n${check}\nrequire_own_path ${owner} "${target}"`, {});
  fs.mkdirSync(path.join(home, "real", "state"), { recursive: true });
  fs.symlinkSync(scratch(t), path.join(home, "linked"));
  assert.equal(run(path.join(home, "real", "state")).status, 0);
  assert.equal(run(path.join(home, "real", "absent")).status, 0);
  assert.match(run(path.join(home, "linked", "state")).stdout, /is a link/);
  if (process.getuid() !== 0) assert.match(run(path.join(home, "real", "state"), "nobody").stdout, /belongs to/);
});
