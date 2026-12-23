import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { sealStaticBundle, staticSitePlugin } from "./web-static-site.mjs";
import { checkStaticDist } from "./web-dist-check.mjs";

const csp = "default-src 'none'; frame-ancestors 'none'";
const options = {
  app: "demo-web",
  version: "1.2.3",
  commit: "abc",
  inputs: { apiOrigin: null },
  csp,
  headers: {
    comment: "Generated.",
    rules: [
      { path: "/*", headers: { "Content-Security-Policy": csp } },
      { path: "/assets/*", headers: { "Cache-Control": "immutable" } },
    ],
  },
};
const page = '<head><meta http-equiv="Content-Security-Policy" content="x" /><script type="module" src="/assets/a.js"></script></head>\n';
const bundle = (source = page) => ({
  "index.html": { type: "asset", source },
  "assets/a.js": { type: "chunk", code: "export {};\n" },
});
const hex = (text) => createHash("sha256").update(text).digest("hex");

test("index.html is tagged and both generated files have their exact bytes", () => {
  const output = bundle();
  const [headers, manifest] = sealStaticBundle(output, options);
  const integrity = `sha384-${createHash("sha384").update("export {};\n").digest("base64")}`;
  const tagged = page.replace('src="/assets/a.js">', `src="/assets/a.js" integrity="${integrity}">`);
  assert.equal(output["index.html"].source, tagged);
  assert.equal(headers.source, `# Generated.\n/*\n  Content-Security-Policy: ${csp}\n\n/assets/*\n  Cache-Control: immutable\n`);
  const entry = (name, text) => ({ path: name, sha256: hex(text), bytes: Buffer.byteLength(text) });
  const expected = {
    schema: 1, app: "demo-web", version: "1.2.3", commit: "abc", apiOrigin: null, csp, hash: "sha256",
    files: [entry("_headers", headers.source), entry("assets/a.js", "export {};\n"), entry("index.html", tagged)],
  };
  assert.equal(manifest.source, `${JSON.stringify(expected, null, 2)}\n`);
});

test("sealing refuses a page or options that would ship unprotected", () => {
  assert.throws(() => sealStaticBundle({}, options), /index.html is missing/);
  assert.throws(() => sealStaticBundle(bundle("<head></head>"), options), /no script or stylesheet tag/);
  assert.throws(() => sealStaticBundle(bundle(`${page}<script>go()</script>`), options), /inline script/);
  assert.throws(() => sealStaticBundle(bundle(), { ...options, csp: "default-src *" }), /no header rule/);
  assert.throws(() => sealStaticBundle(bundle(), { ...options, inputs: { files: "x" } }), /may not set files/);
  assert.throws(() => sealStaticBundle(bundle(), { ...options, inputs: { apiOrigin: undefined } }), /undefined/);
  const injected = { comment: "x", rules: [{ path: "/*", headers: { "Content-Security-Policy": csp, X: "a\n  Y: b" } }] };
  assert.throws(() => sealStaticBundle(bundle(), { ...options, headers: injected }), /bad value of X/);
});

function withDist(run) {
  const dist = mkdtempSync(path.join(tmpdir(), "web-dist-"));
  try {
    const output = bundle();
    const assets = sealStaticBundle(output, options);
    mkdirSync(path.join(dist, "assets"));
    writeFileSync(path.join(dist, "index.html"), output["index.html"].source);
    writeFileSync(path.join(dist, "assets/a.js"), output["assets/a.js"].code);
    for (const asset of assets) writeFileSync(path.join(dist, asset.fileName), asset.source);
    run(dist);
  } finally {
    rmSync(dist, { recursive: true, force: true });
  }
}

/** Rewrites one file and lists its new hash, so that only the content check can refuse it. */
function relist(dist, name, text) {
  writeFileSync(path.join(dist, name), text);
  const manifest = JSON.parse(sealStaticBundle(bundle(), options)[1].source);
  for (const entry of manifest.files) if (entry.path === name) entry.sha256 = hex(text);
  writeFileSync(path.join(dist, "build-manifest.json"), JSON.stringify(manifest));
}

test("a sealed dist passes, and passes again with its hash file present", () => withDist((dist) => {
  const first = checkStaticDist(dist);
  assert.match(first, /^[0-9a-f]{64} {2}build-manifest\.json\n$/);
  assert.equal(checkStaticDist(dist), first);
}));

test("a changed, unlisted or missing file and an empty manifest are refused", () => {
  withDist((dist) => {
    writeFileSync(path.join(dist, "assets/a.js"), "changed");
    assert.throws(() => checkStaticDist(dist), /does not match the manifest/);
  });
  withDist((dist) => {
    writeFileSync(path.join(dist, "assets/extra.js"), "x");
    assert.throws(() => checkStaticDist(dist), /does not list exactly/);
  });
  withDist((dist) => {
    rmSync(path.join(dist, "assets/a.js"));
    assert.throws(() => checkStaticDist(dist), /does not match the manifest/);
  });
  withDist((dist) => {
    writeFileSync(path.join(dist, "build-manifest.json"), '{"files":[]}');
    assert.throws(() => checkStaticDist(dist), /lists no files/);
  });
});

test("inline script, a third-party URL, a missing policy and a missing frame-ancestors are refused", () => {
  for (const [name, text, message] of [
    ["index.html", `${page}<script>go()</script>`, /inline script/],
    ["index.html", `${page}<link href="https://cdn.example.test/a.css">`, /third-party URL/],
    ["index.html", "<head></head>", /no CSP/],
    ["_headers", "/*\n", /no frame-ancestors/],
  ]) {
    withDist((dist) => {
      relist(dist, name, text);
      assert.throws(() => checkStaticDist(dist), message);
    });
  }
});

test("the plugin runs last, in builds only, and emits both generated files as assets", () => {
  const plugin = staticSitePlugin(options);
  assert.deepEqual([plugin.enforce, plugin.apply, plugin.generateBundle.order], ["post", "build", "post"]);
  const emitted = [];
  plugin.generateBundle.handler.call({ emitFile: (file) => emitted.push(file) }, {}, bundle());
  assert.deepEqual(emitted, sealStaticBundle(bundle(), options).map((asset) => ({ type: "asset", ...asset })));
});

test("the dist check exits 1 on a refusal and 2 on bad usage", () => {
  const cli = fileURLToPath(new URL("./web-dist-check.mjs", import.meta.url));
  const run = (...args) => spawnSync(process.execPath, [cli, ...args], { encoding: "utf8", windowsHide: true });
  const empty = mkdtempSync(path.join(tmpdir(), "static-dist-empty-"));
  try {
    assert.equal(run("--dist", empty).status, 1);
    assert.equal(run().status, 2);
  } finally {
    rmSync(empty, { recursive: true, force: true });
  }
});
