// Runs the built Worker in Cloudflare's local runtime until the test that started it ends.
// A line on stdin puts the relay to sleep: its memory goes, its storage and connections stay.
import { createInterface } from "node:readline";
import { createTestHarness } from "wrangler";

const [OWNERS, MONTHLY_GB] = process.argv.slice(2);
const configPath = new URL("../wrangler.toml", import.meta.url);
const relay = createTestHarness({ workers: [{ configPath, vars: { OWNERS, MONTHLY_GB } }] });
console.log(`Ready on ${(await relay.listen()).url}`);
for await (const _ of createInterface({ input: process.stdin })) {
  await relay.getWorker().evictDurableObject("Relay", { name: "relay", webSockets: "hibernate" });
  console.log("Asleep");
}
await relay.close();
process.exit();
