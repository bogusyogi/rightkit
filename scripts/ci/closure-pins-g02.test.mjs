// G02 regression for the six stale closure pins of @rightkit/agent-ui-approvals 0.2.2 (bogusyogi/orthic#36 proposal 7;
// the reviewer's verdict on #2189 asks for a durable old-red/new-green regression).
// Publish run 48393649888 failed its Windows verify with "Package subpath './countdown' is not defined by "exports"":
// the reviewed consumer closure pinned platform-ui 0.4.1 while 0.2.2 imports platform-ui/countdown (from 0.4.4), and five
// more direct pins were below the ranges 0.2.2 declares. The inputs below are the real ones, copied from the repository:
// the unit's dependencies and its workspace siblings' versions at 24a8852e7^1 (main just before #2189), and the closure's
// pins before (24a8852e7^1) and after (24a8852e7) the fix. They are frozen here because CI checks out without history.
import test from "node:test";
import assert from "node:assert/strict";
import { closurePinsOutsideRanges } from "../preflight.mjs";

const manifest = {
  name: "@rightkit/agent-ui-approvals",
  version: "0.2.2",
  dependencies: {
    "@rightkit/app-update": "workspace:^", "@rightkit/mail-ui": "workspace:^", "@rightkit/platform-ui": "workspace:^",
    "@rightkit/react-shell": "workspace:^", "@rightkit/settings-ui": "workspace:^", "@rightkit/system-ui": "workspace:^",
    "@tauri-apps/api": "^2.12.4", "lucide-react": "^1.57.0",
  },
  peerDependencies: { react: ">=18 <21" },
};
const siblings = new Map(Object.entries({
  "@rightkit/app-update": "0.4.9", "@rightkit/mail-ui": "0.2.2", "@rightkit/platform-ui": "0.4.6",
  "@rightkit/react-shell": "0.7.10", "@rightkit/settings-ui": "0.7.9", "@rightkit/system-ui": "0.2.2",
}).map(([name, version]) => [name, { manifest: { name, version } }]));
const shared = { react: "19.3.1", "react-dom": "19.3.1", "@rightkit/ci": "0.3.2", "@rightkit/logs": "0.1.6" };
const before = { ...shared, "@rightkit/app-update": "0.4.4", "@rightkit/mail-ui": "0.2.1", "@rightkit/platform-ui": "0.4.1",
  "@rightkit/react-shell": "0.7.4", "@rightkit/settings-ui": "0.7.2", "@rightkit/system-ui": "0.2.1" };
const after = { ...shared, "@rightkit/app-update": "0.4.9", "@rightkit/mail-ui": "0.2.2", "@rightkit/platform-ui": "0.4.6",
  "@rightkit/react-shell": "0.7.10", "@rightkit/settings-ui": "0.7.9", "@rightkit/system-ui": "0.2.2" };

test("G02 refuses the six stale pins that failed agent-ui-approvals 0.2.2's Windows verify (old red)", () => {
  const found = closurePinsOutsideRanges(manifest, { closure: { install: before } }, siblings);
  assert.deepEqual(found.map((f) => `${f.dep} ${f.pin} ${f.range}`).sort(), [
    "@rightkit/app-update 0.4.4 ^0.4.9",
    "@rightkit/mail-ui 0.2.1 ^0.2.2",
    "@rightkit/platform-ui 0.4.1 ^0.4.6",
    "@rightkit/react-shell 0.7.4 ^0.7.10",
    "@rightkit/settings-ui 0.7.2 ^0.7.9",
    "@rightkit/system-ui 0.2.1 ^0.2.2",
  ]);
});

test("G02 accepts the closure #2189 landed (new green)", () => {
  assert.deepEqual(closurePinsOutsideRanges(manifest, { closure: { install: after } }, siblings), []);
});

test("G02 reads workspace:~ and workspace:* the way pnpm packs them, and checks peers", () => {
  const m = { dependencies: { "@rightkit/platform-ui": "workspace:~" }, peerDependencies: { react: ">=18 <21" } };
  assert.deepEqual(closurePinsOutsideRanges(m, { closure: { install: { "@rightkit/platform-ui": "0.5.0", react: "21.0.0" } } }, siblings)
    .map((f) => `${f.dep} ${f.range}`), ["@rightkit/platform-ui ~0.4.6", "react >=18 <21"]);
  const star = { dependencies: { "@rightkit/platform-ui": "workspace:*" } };
  assert.equal(closurePinsOutsideRanges(star, { closure: { install: { "@rightkit/platform-ui": "0.4.5" } } }, siblings).length, 1);
  assert.equal(closurePinsOutsideRanges(star, { closure: { install: { "@rightkit/platform-ui": "0.4.6" } } }, siblings).length, 0);
});
