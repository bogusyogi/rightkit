// Runs the built Worker in Cloudflare's local runtime until the test that started it ends.
// A line on stdin puts the mailbox to sleep: its memory goes, its storage and connections stay.
import { createInterface } from "node:readline";
import { createTestHarness } from "wrangler";

const vars = JSON.parse(process.argv[2]);
const configPath = new URL("../wrangler.toml", import.meta.url);
const mailbox = createTestHarness({ workers: [{ configPath, vars }] });
console.log(`Ready on ${(await mailbox.listen()).url}`);
for await (const _ of createInterface({ input: process.stdin })) {
  await mailbox.getWorker().evictDurableObject("Mailbox", { name: "mailbox", webSockets: "hibernate" });
  console.log("Asleep");
}
await mailbox.close();
process.exit();
