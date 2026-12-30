// The built Worker in Cloudflare's local runtime with a circle, until the test ends. Lines on stdin are orders:
// a JSON list of entries replaces the roster; "sleep <class> <name>" drops that object's memory and keeps its
// storage and connections; "break" makes the roster unreadable.
import { createInterface } from "node:readline";
import { createTestHarness } from "wrangler";

// The Worker's outgoing requests come through here. A stand-in answers for the TURN provider, and nothing else
// leaves this computer: a real request could carry a real credential.
let issued = 0;
globalThis.fetch = async (input) => {
  const url = new URL(typeof input === "string" ? input : input.url);
  if (url.hostname !== "rtc.live.cloudflare.com") throw new Error(`no outbound requests in tests: ${url.host}`);
  console.log(`Provider ${url.pathname}`);
  if (url.pathname.endsWith("/revoke")) return new Response(null, { status: 204 });
  const username = `user-${++issued}`;
  const iceServers = [{ urls: ["turn:turn.invalid:3478"], username, credential: "c" }];
  return new Response(JSON.stringify({ iceServers }), { status: 201 });
};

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
  if (line.startsWith("sleep ")) {
    const [, className, name] = line.split(" ");
    await worker.evictDurableObject(className, { name, webSockets: "hibernate" });
    console.log("Asleep");
    continue;
  }
  if (line === "break") {
    await db.prepare("ALTER TABLE v2_roster RENAME TO v2_roster_gone").run();
    console.log("Broken");
    continue;
  }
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
