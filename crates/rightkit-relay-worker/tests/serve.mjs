// Runs the built Worker in Cloudflare's local runtime until the test that started it ends.
import { createTestHarness } from "wrangler";

const configPath = new URL("../wrangler.toml", import.meta.url);
const relay = createTestHarness({ workers: [{ configPath, vars: { OWNERS: process.argv[2] } }] });
console.log(`Ready on ${(await relay.listen()).url}`);
process.stdin.resume().on("end", () => relay.close().then(() => process.exit()));
