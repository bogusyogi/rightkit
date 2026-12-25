import { createHash } from "node:crypto";
import { existsSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { spawnSync } from "./background-process.mjs";

const read = (tool, args, file, input) => {
  const result = spawnSync(`/usr/bin/${tool}`, args, { input, encoding: "utf8", timeout: 30_000 });
  if (result.status !== 0 || result.error) throw new Error(`${tool} failed while checking signed policy for ${file}`);
  return result;
};

function plistDictionary(bytes, file) {
  const parsed = JSON.parse(read("plutil", ["-convert", "json", "-o", "-", "-"], file, bytes).stdout);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error(`expected an entitlements dictionary for ${file}`);
  return parsed;
}

// A valid signature can carry the wrong policy. Read every signed slice,
// including slices the signing host cannot execute. Never log the plist.
export function readBackMacPolicy({ file, identifier, entitlements, preserved }) {
  if (!/\.app\/?$/.test(file) && !entitlements && !preserved && (!identifier || /\.dmg$/i.test(file))) return null;
  let executable = file;
  if (statSync(file).isDirectory()) {
    const info = ["Contents/Info.plist", "Resources/Info.plist", "Info.plist"].map((rel) => path.join(file, rel)).find((p) => existsSync(p));
    if (!info) throw new Error(`missing Info.plist for ${file}`);
    const field = (key) => read("plutil", ["-extract", key, "raw", "-o", "-", "--", info], file).stdout.trim();
    const name = field("CFBundleExecutable");
    if (!name || path.basename(name) !== name || name === "." || name === "..") throw new Error(`invalid CFBundleExecutable for ${file}`);
    executable = info === path.join(file, "Contents", "Info.plist") ? path.join(file, "Contents", "MacOS", name) : path.join(file, name);
    identifier ??= field("CFBundleIdentifier");
  }
  const architectures = read("lipo", ["-archs", executable], file).stdout.trim().split(/\s+/);
  if (new Set(architectures).size !== architectures.length || architectures.some((arch) => !/^[a-zA-Z0-9_]+$/.test(arch))) {
    throw new Error(`cannot identify signed architectures for ${file}`);
  }
  const bytes = entitlements ? readFileSync(entitlements) : preserved;
  const expected = bytes ? plistDictionary(bytes, file) : {};
  for (const arch of architectures) {
    const result = read("codesign", ["--display", "--verbose=2", "--arch", arch, "--xml", "--entitlements", "-", file], file);
    const signedId = /^Identifier=(.+)$/m.exec(result.stderr)?.[1];
    if (!signedId || (identifier !== undefined && signedId !== identifier)) throw new Error(`signed identifier mismatch for ${file} (${arch})`);
    identifier = signedId;
    const actual = result.stdout.trim() ? plistDictionary(result.stdout, file) : {};
    if (!isDeepStrictEqual(expected, actual)) throw new Error(`signed entitlements mismatch for ${file} (${arch})`);
  }
  return { identifier, architectures, entitlementsSha256: bytes ? createHash("sha256").update(bytes).digest("hex") : null };
}

// The nested signing receipt lives outside the seal. Bind the checked entries
// to the main signing receipt so desktop publication can check the same proof.
export function assertMacPolicyReceipt(receipt, target, root) {
  if (!target?.macPackage) return;
  const fail = (file) => { throw new Error(`missing or invalid signed code policy for ${file}`); };
  const apps = receipt.files.filter((item) => /\.app\/?$/.test(item.file));
  if (apps.length !== 1) fail("the packaged Mac app");
  const [app] = apps;
  const check = (item, label, expected = {}) => {
    const policy = item?.codePolicy;
    if (!policy?.identifier || !Array.isArray(policy.architectures) || !policy.architectures.length
      || !policy.architectures.every((arch) => typeof arch === "string" && arch.length)
      || item.identity !== receipt.identity || item.codesign !== "strict-valid" || item.timestampPresent !== true
      || !/^[a-f0-9]{64}$/.test(item.after?.sha256 ?? "") || policy.entitlementsSha256 !== (item.entitlements?.sha256 ?? null)
      || (expected.identifier && expected.identifier !== policy.identifier)) fail(label);
    if (expected.entitlements) {
      const file = path.resolve(root, expected.entitlements);
      const rel = path.relative(root, file);
      if (rel === ".." || rel.startsWith(".." + path.sep) || path.isAbsolute(rel)
        || createHash("sha256").update(readFileSync(file)).digest("hex") !== policy.entitlementsSha256) fail(label);
    }
  };
  const sign = target.sign ?? {};
  const main = sign.prePackageFiles?.find((entry) => /\.app\/?$/.test(entry?.file ?? entry));
  check(app, app.file, main);
  const byPath = new Map();
  for (const item of receipt.nestedCode ?? []) {
    // Compared with `embed`, which the config writes with forward slashes on every host.
    const rel = path.relative(app.file, item.file).split(path.sep).join("/");
    if (!rel || rel.startsWith("../") || rel === ".." || path.isAbsolute(rel) || byPath.has(rel)) fail(item.file);
    check(item, rel);
    byPath.set(rel, item);
  }
  for (const helper of target.macPackage.helperApps ?? []) {
    if (helper.entitlements) check(byPath.get(helper.to), helper.to, { entitlements: helper.entitlements });
  }
  for (const helper of target.macPackage.nativeHelpers ?? []) {
    if (helper.kind !== "app" && !helper.entitlements) continue;
    const item = byPath.get(helper.embed);
    check(item, helper.embed, { identifier: helper.info?.bundleId, entitlements: helper.entitlements });
    if (helper.universal && !app.codePolicy.architectures.every((arch) => item.codePolicy.architectures.includes(arch))) fail(helper.embed);
  }
  // `sign.entitlements` may also be one path, which names no nested code.
  const entitlements = typeof sign.entitlements === "string" ? {} : sign.entitlements ?? {};
  for (const key of new Set([...Object.keys(sign.identifiers ?? {}), ...Object.keys(entitlements)])) {
    if (!/[*?]/.test(key)) check(byPath.get(path.normalize(key)), key, { identifier: sign.identifiers?.[key], entitlements: entitlements[key] });
  }
}
