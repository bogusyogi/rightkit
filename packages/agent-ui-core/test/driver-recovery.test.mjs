import { test } from "node:test";
import assert from "node:assert/strict";
import { describeDriverRecovery } from "@rightkit/agent-ui-core/lib/daemon/drivers";

const failed = (extra) => ({ lifecycle: "failed", version: { protocolVersion: "runtime-managed" }, ...extra });

test("a failed binding is an unsupported version only when the daemon says so", () => {
  assert.equal(describeDriverRecovery(failed({}), null), null);
  assert.equal(describeDriverRecovery(failed({ failureReason: null }), null), null);
  assert.equal(describeDriverRecovery(failed({ failureReason: "unsupported_schema" }), null), "unsupported_schema");
  assert.equal(describeDriverRecovery(failed({ failureReason: "lease_expired" }), null), "lease_expired");
});
