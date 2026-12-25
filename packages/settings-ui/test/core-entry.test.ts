// The public surface: the root entry keeps the 0.3.x names, the package exports keep their subpaths, and the feature peers stay
// optional so the core entry loads without them.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const root = process.cwd();

const IMPORT = /(?:import|export)\s+(?:type\s+)?(?:[^'"`;]*?\s+from\s+)?["']([^"']+)["']/g;

/** Walk relative imports from `entry`; collect every bare specifier (runtime and type-only) on the way. */
function bareImports(entry: string, ext: string[]): { bare: Set<string>; files: string[] } {
  const bare = new Set<string>();
  const seen = new Set<string>();
  const queue = [entry];
  while (queue.length) {
    const file = queue.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    const text = readFileSync(file, "utf8");
    for (const m of text.matchAll(IMPORT)) {
      const spec = m[1]!;
      if (spec.startsWith(".")) {
        const base = resolve(dirname(file), spec).replace(/\.js$/, "");
        const hit = ext.map((e) => base + e).find((f) => existsSync(f));
        if (!hit) throw new Error(`cannot resolve ${spec} from ${file}`);
        queue.push(hit);
      } else bare.add(spec);
    }
  }
  return { bare, files: [...seen].map((f) => f.slice(root.length + 1)).sort() };
}

describe("@rightkit/settings-ui/core without its optional peers", () => {
  const src = bareImports(join(root, "src/core.ts"), [".ts", ".tsx"]);
  it("source: imports only react", () => {
    expect([...src.bare].sort()).toEqual(["react"]);
  });
});

describe("public entries", () => {
  it("the root entry still re-exports the whole 0.3.x surface", async () => {
    const [root_, core, std] = await Promise.all([import("../src/index.js"), import("../src/core.js"), import("../src/standard-entry.js")]);
    for (const name of Object.keys(core)) expect(root_).toHaveProperty(name);
    for (const name of Object.keys(std)) expect(root_).toHaveProperty(name);
    for (const name of ["SettingsPanel", "SettingRow", "SettingsGroup", "standardSections", "useLicenseSection", "useDoctor", "sectionIcons", "createMemorySettings", "createShellBackends", "useSettings", "mergeSections"]) expect(root_).toHaveProperty(name);
  });
});

describe("package.json", () => {
  const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as { exports: Record<string, unknown>; peerDependencies: Record<string, string>; peerDependenciesMeta: Record<string, { optional?: boolean }> };
  it("exposes exactly these subpaths", () => {
    expect(Object.keys(pkg.exports).sort()).toEqual([
      ".",
      "./account-logins-logic",
      "./appearance",
      "./core",
      "./headless",
      "./launcher-lists-logic",
      "./nearby-share-logic",
      "./order-rows-logic",
      "./owner-pin-logic",
      "./path-lists-logic",
      "./permissions-logic",
      "./pin-rows-logic",
      "./remote-access-logic",
      "./remote-approvals-logic",
      "./rows-logic",
      "./secure-box-logic",
      "./service-rows-logic",
      "./service-updates-logic",
      "./settings.css",
      "./shell-adapter",
      "./standard",
      "./window-shortcuts-logic",
    ]);
  });
  it("marks feature peers optional so the core entry can load without them", () => {
    for (const peer of ["@rightkit/license", "@rightkit/logs", "@rightkit/theme", "@rightkit/app-update"]) expect(pkg.peerDependencies[peer]).toBeDefined();
    for (const peer of ["@rightkit/license", "@rightkit/logs", "@rightkit/theme", "@rightkit/app-update"]) expect(pkg.peerDependenciesMeta[peer]).toEqual({ optional: true });
  });
});
