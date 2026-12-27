// The fixtures' registry stands in for the real one only while the resolver asks through something it replaces. In 0.6.120-rc.60 the resolver
// moved from fetch to https.get, and the fixture builds asked the live npm registry.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { registryEnv } from "./test-support/admission.mjs";
import { tempRoot } from "./test-support/temp-roots.mjs";

test("the resolver's own request is answered by the fixture registry, never by the network", () => {
  const resolver = pathToFileURL(path.join(path.dirname(fileURLToPath(import.meta.url)), "rightkit-registry-resolver.mjs")).href;
  const ask = `
    import net from "node:net";
    net.Socket.prototype.connect = () => { throw new Error("reached for the network"); };
    const { freshFetch } = await import(${JSON.stringify(resolver)});
    const statuses = [];
    // Real packages: the live registries would answer 200. The fixture app locks nothing, so its registry has none.
    for (const url of ["https://registry.npmjs.org/@rightkit%2frelease", "https://index.crates.io/ri/gh/rightkit-fs"]) statuses.push((await freshFetch(url)).status);
    console.log(JSON.stringify(statuses));`;
  const said = execFileSync(process.execPath, ["--input-type=module", "-e", ask], { encoding: "utf8", env: { ...process.env, ...registryEnv(tempRoot("rk-empty-app-")) } });
  assert.deepEqual(JSON.parse(said), [404, 404]);
});
