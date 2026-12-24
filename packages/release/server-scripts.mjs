#!/usr/bin/env node
// The server scripts of a relay host and of a headless engine host, written from templates/server-scripts
// with the app's names, paths and sentences. The rules (user separation, unit hardening, firewall, byte
// budget, restart on revocation, certificate checks, rollback) are the templates'. These scripts run as root: run this in the app just
// before the files are copied to the server, and every value is checked against its own shape.
//   node node_modules/@rightkit/release/server-scripts.mjs --set <relay|engine> --values <file.json> --out <dir>
import * as nodeFs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

// A user, command or unit name the scripts also build shell identifiers from.
const IDENT = /^[a-z][a-z0-9]*$/;
const ACCOUNT = /^[a-z_][a-z0-9_-]*$/;
const NOT_ROOT_IDENT = /^(?!root$)[a-z][a-z0-9]*$/;
const NOT_ROOT_ACCOUNT = /^(?!root$)[a-z_][a-z0-9_-]*$/;
const UNIT = /^[A-Za-z0-9_-]+\.service$/;
// An absolute path with no space, no "..", and no hidden folder.
const SEGMENTS = String.raw`(?:\/[A-Za-z0-9_][A-Za-z0-9._-]*)+`;
const PATH = new RegExp(`^${SEGMENTS}$`);
// A path inside a folder another value names.
const INSIDE = /^[A-Za-z0-9_][A-Za-z0-9._-]*(?:\/[A-Za-z0-9_][A-Za-z0-9._-]*)*$/;
const PATHS = new RegExp(`^${SEGMENTS}(?: ${SEGMENTS})*$`);
// systemd InaccessiblePaths: a leading "-" allows a path that does not exist.
const HIDDEN = new RegExp(`^-?${SEGMENTS}(?: -?${SEGMENTS})*$`);
const HOST = /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)+$/;
const TITLE = /^[A-Za-z0-9][A-Za-z0-9._-]*(?: [A-Za-z0-9._-]+)*$/;
const ISSUE = /^[A-Za-z0-9][A-Za-z0-9._/#-]*$/;
// Text the scripts print: no character a shell or a printf format reads.
const WORDS = /^[^"'`$\\%@\r\n]+$/;
const PORT = /^[1-9][0-9]{0,4}$/;
const HOSTS = { each: HOST };
const IPV4 = /^(?:(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])\.){3}(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])$/;
const CONTAINER = /^[A-Za-z0-9][A-Za-z0-9_.-]*$/;

export const SERVER_SCRIPT_SETS = Object.freeze({
  relay: Object.freeze({
    values: Object.freeze({
      unit: UNIT,
      configDir: PATH,
      allowList: PATH,
      grants: PATH,
      revokeStateDir: PATH,
      cutoffStateDir: PATH,
      // The admission setup gives this user the grant folder.
      name: NOT_ROOT_IDENT,
      product: TITLE,
      issue: ISSUE,
      host: HOST,
      httpsPort: PORT,
      quicPort: PORT,
      callbackPort: PORT,
      // The relay, its mailbox and the website run as unprivileged accounts; root would undo that.
      relayUser: NOT_ROOT_ACCOUNT,
      mailboxUser: NOT_ROOT_ACCOUNT,
      admitGroup: NOT_ROOT_ACCOUNT,
      siteUser: NOT_ROOT_ACCOUNT,
      binDir: PATH,
      nginxDir: PATH,
      // These three are inside nginxDir.
      nginxConf: INSIDE,
      nginxCerts: INSIDE,
      webroot: INSIDE,
      nginxReload: PATH,
      container: CONTAINER,
      hiddenPaths: HIDDEN,
      blockedService: IDENT,
      blockedPort: PORT,
      sites: HOSTS,
      admissionHint: WORDS,
      mailboxCommand: WORDS,
      vendor: TITLE,
      relayIssue: ISSUE,
      admissionIssue: ISSUE,
      admitUser: NOT_ROOT_ACCOUNT,
      nginxUpstream: IPV4,
      // The two folders as the web server sees them.
      nginxCertMount: PATH,
      nginxChallengeMount: PATH,
    }),
    scripts: Object.freeze([
      Object.freeze({ template: "relay-revoke.sh", file: () => "relay-revoke.sh" }),
      Object.freeze({ template: "relay-cutoff.sh", file: () => "relay-cutoff.sh" }),
      Object.freeze({ template: "relay-cert-deploy.sh", file: () => "relay-cert-deploy.sh" }),
      // These two install what stands beside them: run them from a folder holding the rendered scripts, the
      // unit files and relay.nginx.conf.
      Object.freeze({ template: "harden-live-relay.sh", file: () => "harden-live-relay.sh" }),
      Object.freeze({ template: "mailbox-setup.sh", file: () => "mailbox-setup.sh" }),
      Object.freeze({ template: "admission-setup.sh", file: () => "admission-setup.sh" }),
      Object.freeze({ template: "iroh-relay.service", file: () => "iroh-relay.service" }),
      Object.freeze({ template: "rightkit-mesh-admission.service", file: () => "rightkit-mesh-admission.service" }),
      Object.freeze({ template: "rightkit-mesh-mailbox.service", file: () => "rightkit-mesh-mailbox.service" }),
      Object.freeze({ template: "relay-revoke.path", file: () => "relay-revoke.path" }),
      Object.freeze({ template: "relay-revoke.service", file: () => "relay-revoke.service" }),
      Object.freeze({ template: "relay-revoke.timer", file: () => "relay-revoke.timer" }),
      Object.freeze({ template: "relay-cutoff.service", file: () => "relay-cutoff.service" }),
      Object.freeze({ template: "relay-cutoff.timer", file: () => "relay-cutoff.timer" }),
      Object.freeze({ template: "relay.nginx.conf", file: () => "relay.nginx.conf" }),
      Object.freeze({ template: "relay.toml.example", file: () => "relay.toml.example" }),
    ]),
  }),
  engine: Object.freeze({
    values: Object.freeze({
      // These two are the unprivileged accounts the scripts separate work into; root would undo that.
      name: NOT_ROOT_IDENT,
      product: TITLE,
      vendor: TITLE,
      issue: ISSUE,
      siteUser: NOT_ROOT_ACCOUNT,
      relayHost: HOST,
      hiddenPaths: HIDDEN,
      blockedPaths: PATHS,
      blockedNote: WORDS,
      sandboxPaths: PATHS,
      blockedService: IDENT,
      blockedPort: PORT,
      sites: HOSTS,
      sitesNote: WORDS,
    }),
    scripts: Object.freeze([
      Object.freeze({ template: "user.sh.in", file: (values) => `${values.name}-user.sh` }),
      Object.freeze({ template: "inbox.sh.in", file: (values) => `${values.name}-inbox.sh` }),
      Object.freeze({ template: "always-on.sh.in", file: (values) => `${values.name}-always-on.sh` }),
    ]),
  }),
});

// @ALLOW_LIST@ in a template is the value `allowList`.
const keyOf = (token) => token.toLowerCase().replace(/_([a-z])/g, (_, c) => c.toUpperCase());

function setOf(set) {
  if (!Object.hasOwn(SERVER_SCRIPT_SETS, set)) throw new Error(`server scripts: the set is one of ${Object.keys(SERVER_SCRIPT_SETS).join(", ")}`);
  return SERVER_SCRIPT_SETS[set];
}

export function checkServerScriptValues(set, values) {
  const shapes = setOf(set).values;
  if (!values || typeof values !== "object" || Array.isArray(values)) throw new Error("server scripts: the values must be an object");
  const unknown = Object.keys(values).filter((key) => !Object.hasOwn(shapes, key));
  if (unknown.length) throw new Error(`server scripts: unknown value(s): ${unknown.join(", ")}`);
  for (const [key, shape] of Object.entries(shapes)) {
    const value = values[key];
    const fits = shape.each
      ? Array.isArray(value) && value.length > 0 && value.every((item) => typeof item === "string" && shape.each.test(item))
      : typeof value === "string" && shape.test(value);
    if (!fits) throw new Error(`server scripts: value ${key} is missing or holds a character the scripts cannot carry`);
  }
  return values;
}

// Tokens worked out from a value: `name` in capitals, `unit` without its suffix, the folder of `nginxConf`.
const DERIVED = Object.freeze({
  nameUpper: ["name", (name) => name.toUpperCase()],
  unitName: ["unit", (unit) => unit.replace(/\.service$/, "")],
  revokeStateName: ["revokeStateDir", (dir) => path.posix.basename(dir)],
  cutoffStateName: ["cutoffStateDir", (dir) => path.posix.basename(dir)],
  nginxConfFolder: ["nginxConf", (file) => path.posix.dirname(file)],
});

// A template line holding @SITE@ is written once for each entry of `sites`.
export function renderServerScript(set, template, values) {
  checkServerScriptValues(set, values);
  const fill = (line, site) => line.replace(/@([A-Z_]+)@/g, (_, token) => {
    const key = keyOf(token);
    if (key === "site" && site !== undefined) return site;
    if (Object.hasOwn(DERIVED, key) && Object.hasOwn(values, DERIVED[key][0])) return DERIVED[key][1](values[DERIVED[key][0]]);
    if (!Object.hasOwn(values, key) || typeof values[key] !== "string") throw new Error(`server scripts: the template asks for an unknown value @${token}@`);
    return values[key];
  });
  return template
    .replaceAll("\r\n", "\n")
    .split("\n")
    .flatMap((line) => (line.includes("@SITE@") && values.sites ? values.sites.map((site) => fill(line, site)) : [fill(line)]))
    .join("\n");
}

export function writeServerScripts({ set, values, out, fs = nodeFs }) {
  checkServerScriptValues(set, values);
  const templates = path.join(path.dirname(fileURLToPath(import.meta.url)), "templates", "server-scripts", set);
  // Every script is rendered before the first is written: a bad template leaves no half set behind.
  const rendered = setOf(set).scripts.map(({ template, file }) => ({
    file: path.join(out, file(values)),
    text: renderServerScript(set, fs.readFileSync(path.join(templates, template), "utf8"), values),
  }));
  fs.mkdirSync(out, { recursive: true });
  return rendered.map(({ file, text }) => {
    fs.writeFileSync(file, text);
    fs.chmodSync(file, file.endsWith(".sh") ? 0o755 : 0o644);
    return file;
  });
}

const USAGE = "usage: server-scripts.mjs --set <relay|engine> --values <file.json> --out <dir>";

function main(argv) {
  const flags = new Map();
  for (let i = 0; i < argv.length; i += 2) {
    if (!["--set", "--values", "--out"].includes(argv[i]) || argv[i + 1] === undefined) throw new Error(USAGE);
    flags.set(argv[i], argv[i + 1]);
  }
  if (flags.size !== 3) throw new Error(USAGE);
  const values = JSON.parse(nodeFs.readFileSync(flags.get("--values"), "utf8"));
  for (const file of writeServerScripts({ set: flags.get("--set"), values, out: flags.get("--out") })) console.log(`server scripts: wrote ${file}`);
}

const realOrSelf = (file) => {
  try { return nodeFs.realpathSync(file); } catch { return path.resolve(file); }
};

if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
