// Runs the built Worker in Cloudflare's local runtime until the test that started it ends.
// A line on stdin puts the mailbox to sleep: its memory goes, its storage and connections stay.
import { readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { createTestHarness } from "wrangler";

// The runtime keeps the Durable Object's database under TMPDIR, which the test gives to this process alone.
function sql(query) {
  const found = readdirSync(tmpdir(), { recursive: true }).find(
    (name) => name.includes("Mailbox") && name.endsWith(".sqlite") && !name.endsWith("metadata.sqlite"),
  );
  const database = new DatabaseSync(join(tmpdir(), found), { timeout: 5000 });
  try {
    return database.prepare(query).all();
  } finally {
    database.close();
  }
}

const vars = JSON.parse(process.argv[2]);
const configPath = new URL("../wrangler.toml", import.meta.url);
const mailbox = createTestHarness({ workers: [{ configPath, vars }] });
console.log(`Ready on ${(await mailbox.listen()).url}`);
for await (const line of createInterface({ input: process.stdin })) {
  if (line.startsWith("sql ")) {
    console.log(`Rows ${JSON.stringify(sql(line.slice(4)))}`);
  } else {
    await mailbox.getWorker().evictDurableObject("Mailbox", { name: "mailbox", webSockets: "hibernate" });
    console.log("Asleep");
  }
}
await mailbox.close();
process.exit();
