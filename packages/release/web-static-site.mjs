// Integrity and provenance for a static web build: SHA-384 `integrity` attributes on index.html, a generated `_headers`
// file, and `build-manifest.json` listing every output with its SHA-256 and size. The manifest holds no timestamp, so the
// same inputs give the same file. Header values, names, version and commit come from the app.
import { createHash } from "node:crypto";

const RESERVED = ["schema", "app", "version", "commit", "csp", "hash", "files"];

function bytesOf(file) {
  if (file.type === "chunk") return Buffer.from(file.code, "utf8");
  return typeof file.source === "string" ? Buffer.from(file.source, "utf8") : Buffer.from(file.source);
}

const digest = (algorithm, data, encoding) => createHash(algorithm).update(data).digest(encoding);

function line(value, label) {
  if (typeof value !== "string" || value === "" || /[\r\n]/.test(value)) throw new Error(`static-site: bad ${label} ${JSON.stringify(value)}`);
  return value;
}

/** The `_headers` file (Cloudflare Workers Static Assets format): a comment, then each path with its headers. */
export function headersFile({ comment, rules }) {
  if (!Array.isArray(rules) || rules.length === 0) throw new Error("static-site: headers.rules is empty");
  return [
    `# ${line(comment, "headers comment")}`,
    ...rules.flatMap((rule) => [
      line(rule.path, "header path"),
      ...Object.entries(rule.headers).map(([name, value]) => `  ${line(name, "header name")}: ${line(value, `value of ${name}`)}`),
      "",
    ]),
  ].join("\n");
}

/**
 * Seals a Vite (rolldown) output bundle: tags index.html in place and returns the two assets to emit, `_headers` then
 * `build-manifest.json`. `inputs` are the app's own build inputs, written in the manifest between `commit` and `csp`.
 */
export function sealStaticBundle(bundle, { app, version, commit, inputs = {}, csp, headers }) {
  line(app, "app");
  line(version, "version");
  line(commit, "commit");
  line(csp, "csp");
  for (const [name, value] of Object.entries(inputs)) {
    if (RESERVED.includes(name)) throw new Error(`static-site: inputs may not set ${name}`);
    if (value === undefined) throw new Error(`static-site: input ${name} is undefined and would be left out of the manifest`);
  }
  const headerText = headersFile(headers);
  if (!headers.rules.some((rule) => rule.headers["Content-Security-Policy"] === csp)) {
    throw new Error("static-site: no header rule sends the Content-Security-Policy the manifest records");
  }

  const sri = new Map();
  for (const [name, file] of Object.entries(bundle)) {
    if (name.endsWith(".js") || name.endsWith(".css")) sri.set(`/${name}`, `sha384-${digest("sha384", bytesOf(file), "base64")}`);
  }
  const html = bundle["index.html"];
  if (html === undefined || html.type !== "asset") throw new Error("rightkit-static-site: index.html is missing from the bundle");
  let page = typeof html.source === "string" ? html.source : Buffer.from(html.source).toString("utf8");
  let tagged = 0;
  page = page.replace(/<(?:script|link)\b[^>]*>/g, (tag) => {
    const ref = /\b(?:src|href)="([^"]+)"/.exec(tag)?.[1];
    if (ref === undefined || /\bintegrity=/.test(tag)) return tag;
    const hash = sri.get(ref);
    if (hash === undefined) return tag;
    tagged += 1;
    return tag.replace(/\s*\/?>$/, (end) => ` integrity="${hash}"${end}`);
  });
  if (tagged === 0) throw new Error("rightkit-static-site: no script or stylesheet tag received an integrity attribute");
  if (/<script\b(?![^>]*\bsrc=)/.test(page)) throw new Error("rightkit-static-site: inline script in index.html");
  html.source = page;

  // An asset emitted by the plugin is not in `bundle` yet (rolldown), so `_headers` is hashed from its source directly.
  const headerBytes = Buffer.from(headerText, "utf8");
  const files = [
    ...Object.entries(bundle)
      .filter(([name]) => name !== "_headers")
      .map(([name, file]) => {
        const data = bytesOf(file);
        return { path: name, sha256: digest("sha256", data, "hex"), bytes: data.length };
      }),
    { path: "_headers", sha256: digest("sha256", headerBytes, "hex"), bytes: headerBytes.length },
  ].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  const manifest = { schema: 1, app, version, commit, ...inputs, csp, hash: "sha256", files };
  return [
    { fileName: "_headers", source: headerText },
    { fileName: "build-manifest.json", source: `${JSON.stringify(manifest, null, 2)}\n` },
  ];
}

/** Build-only Vite plugin around `sealStaticBundle`. */
export function staticSitePlugin(options) {
  return {
    name: "rightkit-static-site",
    enforce: "post",
    apply: "build",
    generateBundle: {
      order: "post",
      handler(_outputOptions, bundle) {
        for (const asset of sealStaticBundle(bundle, options)) this.emitFile({ type: "asset", ...asset });
      },
    },
  };
}
