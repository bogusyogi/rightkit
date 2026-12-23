// Discover the same files on Windows and Unix. Keep the admission contract mandatory
// even if its source is accidentally removed from a subsequent checkout.
import { spawnSync } from "node:child_process";
import { readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { realHost } from "../test-support/real-host.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
function discover(dir = "") {
  return readdirSync(path.join(root, dir), { withFileTypes: true }).flatMap((entry) => {
    if (entry.name === "node_modules" || entry.name === ".git") return [];
    const name = dir + entry.name;
    if (entry.isDirectory()) return discover(name + "/");
    return entry.isFile() && name.endsWith(".test.mjs") ? [name] : [];
  });
}

const files = discover().sort();
const [required, ...options] = process.argv.slice(2);
if (!files.includes(required)) throw new Error(`missing required release test: ${required}`);
console.log(`[release] ${files.length} test files`);
// Every test process gets the scratch home, whether or not its file imports the guard itself, and none reaches the live build
// broker by accident. RIGHTKIT_TEST_REAL_HOST=1 leaves the broker guard out (files that import it themselves still have it).
const guards = ["real-home-guard.mjs", ...(realHost ? [] : ["broker-guard.mjs"])]
  .flatMap((name) => ["--import", new URL("../test-support/" + name, import.meta.url).href]);
const result = spawnSync(process.execPath, [...guards, "--test", ...options, ...files.map((file) => "./" + file)], { cwd: root, stdio: "inherit", windowsHide: true });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
