import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const tmp = () => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-control-")); made.push(dir); return dir; };
const write = (root, rel, text) => { const file = path.join(root, rel); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); };
const exe = (root, name, text) => { write(root, name, ""); fs.writeFileSync(path.join(root, name), Buffer.concat([Buffer.from([0x4d, 0x5a]), Buffer.from(text, "latin1")])); return path.join(root, name); };
test("the old embedded control server marker stays refused; the owner-session option names are not that marker", async () => {
  const { assertNoQaControl } = await import("./qa-control-scan.mjs");
  const root = tmp();
  const marked = exe(root, "old.exe", "RIGHTKIT-QA-CONTROL-SERVER-PRESENT");
  assert.throws(() => assertNoQaControl([marked], "release"), /legacy embedded QA control server[\s\S]*old\.exe/); // message reworded by 53c9f6092
  const clean = exe(root, "new.exe", "RIGHTKIT_QA_HIDDEN RIGHTKIT_QA_CONTROL_TOKEN_FILE");
  assert.doesNotThrow(() => assertNoQaControl([clean], "release"));
});
