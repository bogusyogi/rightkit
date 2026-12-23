import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { generateSettings, parseManifest, validate } from "../settings-manifest/index.mjs";

const MANIFEST = `[[setting]]
key = "showClock"
type = "bool"
win = true
win_switch = true
section = "general"
label = "Show clock"
owner_only = false
published_by = "windows"

[[setting]]
key = "secretPath"
type = "string"
win = ""
section = "general"
label = "Secret path"
owner_only = true
published_by = "windows"
`;

function app(manifest = MANIFEST) {
  const root = mkdtempSync(join(tmpdir(), "rk-settings-"));
  const put = (file, text) => {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), text);
  };
  put("manifest.toml", manifest);
  put("names.rs", 'pub const SECTIONS: [&str; 1] = ["general"];\n');
  put("src/settings.rs", 'pub const KEYS: &[&str] = &["secretPath"];\npub const PREFIXES: &[&str] = &[];\nDEFAULT_SECRET_PATH\n');
  put("docs.md", "# Settings\n\n## Later\n");
  return {
    root,
    config: {
      root,
      command: "gen",
      manifest: "manifest.toml",
      sections: ["general"],
      swift: "Settings.swift",
      nameList: { source: "names.rs", constName: "SECTIONS", enumName: "Names", swift: "Names.swift" },
      rust: { path: "src/settings_gen.rs", sources: "src" },
      typescript: "settings.ts",
      docs: { path: "docs.md", intro: "Generated.", anchor: "## Later" },
      ownerKeys: { source: "src/settings.rs", keys: "KEYS", prefixes: "PREFIXES" },
    },
  };
}

test("writes every output and then checks clean", () => {
  const { root, config } = app();
  const quiet = { log: () => {}, error: () => {} };
  try {
    assert.equal(generateSettings(config, { check: true, ...quiet }), 1);
    assert.equal(generateSettings(config, quiet), 0);
    assert.equal(generateSettings(config, { check: true, ...quiet }), 0);
    const rust = readFileSync(join(root, "src/settings_gen.rs"), "utf8");
    assert.match(rust, /\("showClock", true\)/);
    assert.match(rust, /pub const DEFAULT_SECRET_PATH: &str = "";/);
    assert.match(readFileSync(join(root, "settings.ts"), "utf8"), /section: "general";/);
    assert.match(readFileSync(join(root, "docs.md"), "utf8"), /Generated\.[\s\S]*## Later/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("an owner key that the manifest leaves open fails the run", () => {
  const { root, config } = app(MANIFEST.replace("owner_only = true", "owner_only = false"));
  const errors = [];
  try {
    assert.equal(generateSettings(config, { log: () => {}, error: (line) => errors.push(line) }), 1);
    assert.match(errors.join("\n"), /secretPath: owner_only is false/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("rejects an unknown field and an unknown section", () => {
  assert.throws(() => parseManifest("[[setting]]\nnope = true\n", "m.toml"), /m\.toml:2: unknown field nope/);
  assert.throws(() => validate(parseManifest(MANIFEST), ["other"]), /showClock: bad section/);
});
