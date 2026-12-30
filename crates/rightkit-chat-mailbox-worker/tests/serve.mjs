// Runs the built Worker in Cloudflare's local runtime until the test that started it ends.
// A line on stdin puts the mailbox to sleep: its memory goes, its storage and connections stay.
import { readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { createTestHarness } from "wrangler";

// The runtime keeps the Durable Object's database under TMPDIR, which the test gives to this process alone.
// With `alarms`, the runtime's own file, which holds the alarm the object has set.
function sql(query, alarms = false) {
  const found = readdirSync(tmpdir(), { recursive: true }).find(
    (name) => name.includes("Mailbox") && name.endsWith(".sqlite") && name.endsWith("metadata.sqlite") === alarms,
  );
  const database = new DatabaseSync(join(tmpdir(), found), { timeout: 5000 });
  try {
    return database.prepare(query).all();
  } finally {
    database.close();
  }
}

const vars = JSON.parse(process.argv[2]);
// With a circle list, the Worker also has the sync Worker's database, which holds the list.
const listed = Boolean(vars.CIRCLE_ROOT);
const configPath = new URL(listed ? "./wrangler.circle.toml" : "../wrangler.toml", import.meta.url);
const mailbox = createTestHarness({ workers: [{ configPath, vars }] });
const url = (await mailbox.listen()).url;
let database;
if (listed) {
  await mailbox.getWorker().applyD1Migrations("CIRCLE_DB");
  ({ CIRCLE_DB: database } = await mailbox.getWorker().getEnv());
}
// Replaces what the database holds.
async function list(entries) {
  await database.batch([
    database.prepare("DELETE FROM v2_roster"),
    ...entries.map((entry) =>
      database
        .prepare(
          "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at) VALUES (?1, ?2, ?3, 'x', 'x', 'x', 'x', 'x', 0, ?4, 0)",
        )
        .bind(vars.CIRCLE_APP, vars.CIRCLE_ACCOUNT, entry.seq, JSON.stringify(entry)),
    ),
  ]);
}
console.log(`Ready on ${url}`);
for await (const line of createInterface({ input: process.stdin })) {
  if (line.startsWith("list ")) {
    await list(JSON.parse(line.slice(5)));
    console.log("Listed");
  } else if (line.startsWith("meta ")) {
    console.log(`Rows ${JSON.stringify(sql(line.slice(5), true))}`);
  } else if (line.startsWith("sql ")) {
    console.log(`Rows ${JSON.stringify(sql(line.slice(4)))}`);
  } else {
    await mailbox.getWorker().evictDurableObject("Mailbox", { name: "mailbox", webSockets: "hibernate" });
    console.log("Asleep");
  }
}
await mailbox.close();
process.exit();
