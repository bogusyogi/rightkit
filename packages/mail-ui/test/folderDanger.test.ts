// Which toolbar buttons are drawn as danger actions. Written, not compiled, not run.
import test from "node:test";
import assert from "node:assert/strict";
import { isDangerAction, type ThreadAction } from "../src/lib/folderActions";

test("only Discard drafts is a danger toolbar action", () => {
  assert.equal(isDangerAction("delete_drafts"), true);
  const others: ThreadAction[] = ["trash", "spam", "archive", "untrash", "unspam", "star", "snooze"];
  for (const action of others) assert.equal(isDangerAction(action), false, action);
});
