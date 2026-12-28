// Runs the built Worker in Cloudflare's local runtime until the test that started it ends.
import { createInterface } from "node:readline";
import { createTestHarness } from "wrangler";

const [OWNERS] = process.argv.slice(2);
const configPath = new URL("../wrangler.toml", import.meta.url);
const signal = createTestHarness({ workers: [{ configPath, vars: { OWNERS } }] });
console.log(`Ready on ${(await signal.listen()).url}`);
for await (const _ of createInterface({ input: process.stdin }));
await signal.close();
process.exit();
