import test from "node:test";
import assert from "node:assert/strict";
import { compileLaunch } from "./class-a-launch-guard.mjs";
test("the launch guard still refuses pnpm's own cmd relaunch: the early check admits nothing", () => {
  const why = compileLaunch("cmd", ["/d", "/s", "/c", "\"C:\\Users\\x\\pnpm\\.tools\\pnpm\\12.16.1\\bin\\pnpm.cmd ^\"exec^\" ^\"tsc^\"\""]);
  assert.match(String(why), /cmd caret escape/);
});
