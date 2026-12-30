// The built Worker in Cloudflare's local runtime with a circle, until the test ends. A line on stdin is the
// roster: a JSON list of entries, which replaces what the D1 database holds.
import { createInterface } from "node:readline";
import { createTestHarness } from "wrangler";

const [vars] = process.argv.slice(2);
const { CIRCLE_APP, CIRCLE_ACCOUNT } = JSON.parse(vars);
const configPath = new URL("./wrangler.circle.toml", import.meta.url);
const server = createTestHarness({ workers: [{ configPath, vars: JSON.parse(vars) }] });
const url = (await server.listen()).url;
const worker = server.getWorker();
await worker.applyD1Migrations("CIRCLE_DB");
const { CIRCLE_DB: db } = await worker.getEnv();
console.log(`Ready on ${url}`);
for await (const line of createInterface({ input: process.stdin })) {
  const entries = JSON.parse(line);
  await db.batch([
    db.prepare("DELETE FROM v2_roster"),
    ...entries.map((entry) =>
      db
        .prepare(
          "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at) VALUES (?1, ?2, ?3, 'x', 'x', 'x', 'x', 'x', 0, ?4, 0)",
        )
        .bind(CIRCLE_APP, CIRCLE_ACCOUNT, entry.seq, JSON.stringify(entry)),
    ),
  ]);
  console.log("Listed");
}
await server.close();
process.exit();
