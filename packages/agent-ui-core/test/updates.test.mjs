import { test } from "node:test";
import assert from "node:assert/strict";
import { UPDATE_HOST_CONTRACT_VECTORS } from "@rightkit/app-update";
import { createNativeAutoUpdateClient, NativeUpdateClientError, UPDATE_MESSAGES } from "@rightkit/app-update/native";
import { createUpdateController, releaseStatusUrl } from "@rightkit/agent-ui-core/state/updates";

const HANDLE = "handle-1";
const view = (extra = {}) => ({
  available: true,
  kind: "patch",
  version: "0.2.0",
  tier: "patch",
  eligible: true,
  refusal: "none",
  handleId: HANDLE,
  checkedAt: 1,
  fresh: true,
  ...extra,
});
const nothing = () => view({ available: false, kind: undefined, version: undefined, handleId: undefined, eligible: false });

function harness({ checks = [view()], download, install, proVersion = null } = {}) {
  const calls = [];
  const published = [];
  const states = [];
  const latest = [];
  let progress;
  const native = {
    check: async () => {
      const next = checks.length > 1 ? checks.shift() : checks[0];
      if (next instanceof Error) throw next;
      return next;
    },
    download: async (handleId) => {
      calls.push(`download:${handleId}`);
      return download ? download(handleId, progress) : { handleId, state: "downloaded", message: "none" };
    },
    install: async (handleId) => {
      calls.push(`install:${handleId}`);
      return install ?? { state: "installing", message: "none" };
    },
    onProgress: async (callback) => {
      progress = callback;
      return () => {};
    },
    cancel: async () => {},
    status: async () => ({}),
  };
  const controller = createUpdateController(
    createNativeAutoUpdateClient(native, {
      proUpdateVersion: async () => proVersion,
      beginBootProbation: async (version) => void calls.push(`probation:${version}`),
      relaunch: async () => void calls.push("relaunch"),
      onStatus: (status) => published.push(status),
    }),
  );
  return {
    calls,
    published,
    states,
    latest,
    controller,
    check: () => controller.check((version) => latest.push(version), (state) => states.push(state)),
    install: () => controller.install((state) => states.push(state)),
  };
}

const unentitled = (extra = {}) => view({ eligible: false, refusal: "notLicensed", handleId: undefined, ...extra });

test("the host's eligibility decides whether an update is installable", async () => {
  for (const vector of UPDATE_HOST_CONTRACT_VECTORS) {
    const kind = vector.tier === "patch" ? "patch" : "update";
    const offered = vector.eligible ? view({ kind, tier: vector.tier }) : unentitled({ kind, tier: vector.tier });
    const h = harness({ checks: [offered] });
    await h.check();
    const expected = vector.eligible ? `${kind}-available` : "pro-update-available";
    assert.equal(h.states.at(-1), expected, vector.name);
    assert.equal(h.controller.hasPending(), vector.eligible, vector.name);
    await h.install();
    assert.equal(h.calls.includes(`install:${HANDLE}`), vector.eligible, vector.name);
  }
});

test("an unentitled feature update says why", async () => {
  const h = harness({ checks: [unentitled({ kind: "update", tier: "update" })] });
  await h.check();
  assert.deepEqual(h.published.at(-1), { kind: "available", version: "0.2.0", tier: "update", eligible: false, reason: "pro_required" });
});

test("a published feature release is offered, not installed, when the host has nothing", async () => {
  const h = harness({ checks: [nothing()], proVersion: "0.3.0" });
  await h.check();
  assert.deepEqual(h.latest, ["0.3.0"]);
  assert.equal(h.states.at(-1), "pro-update-available");
  await h.install();
  assert.deepEqual(h.calls, []);
});

test("nothing from the host and nothing published is up to date", async () => {
  const h = harness({ checks: [nothing()] });
  await h.check();
  assert.equal(h.states.at(-1), "current");
});

test("boot probation is recorded before the installer, then the app relaunches", async () => {
  const h = harness();
  await h.check();
  await h.install();
  assert.deepEqual(h.calls, [`download:${HANDLE}`, "probation:0.2.0", `install:${HANDLE}`, "relaunch"]);
});

test("a refused install fails without a relaunch and leaves nothing pending", async () => {
  const h = harness({ install: { state: "refused", reason: "revoked", message: "revoked" } });
  await h.check();
  await h.install();
  assert.equal(h.calls.includes("relaunch"), false);
  assert.equal(h.states.at(-1), "failed");
  assert.equal(h.published.at(-1).kind, "error");
  assert.equal(h.controller.hasPending(), false);
});

const failedDownload = (handleId) => ({ handleId, state: "failed", message: "verifyFailed" });

test("a failed download starts neither probation nor the installer", async () => {
  const h = harness({ download: failedDownload });
  await h.check();
  await h.install();
  assert.deepEqual(h.calls, [`download:${HANDLE}`]);
  assert.equal(h.states.at(-1), "failed");
});

test("a native failure code is shown as its fixed text", async () => {
  const h = harness({ download: failedDownload });
  await h.check();
  await h.install();
  assert.deepEqual(h.published.at(-1), { kind: "error", message: UPDATE_MESSAGES.verifyFailed });
});

test("a rejected native check fails", async () => {
  const h = harness({ checks: [new NativeUpdateClientError("network", "networkUnavailable")] });
  await h.check();
  assert.equal(h.states.at(-1), "failed");
  assert.equal(h.published.at(-1).kind, "error");
});

test("a downloaded update installs without downloading again", async () => {
  const h = harness();
  await h.check();
  await h.controller.download();
  assert.equal(h.published.at(-1).kind, "staged");
  assert.deepEqual(h.calls, [`download:${HANDLE}`]);
  await h.install();
  assert.deepEqual(h.calls.filter((call) => call.startsWith("download:")), [`download:${HANDLE}`]);
  assert.ok(h.calls.includes(`install:${HANDLE}`));
});

test("download progress is published for this update's handle only", async () => {
  const h = harness({
    download: (handleId, progress) => {
      progress({ handleId: "other", received: 1, total: 2 });
      progress({ handleId, received: 50, total: 200 });
      return { handleId, state: "downloaded", message: "none" };
    },
  });
  await h.check();
  await h.controller.download();
  assert.deepEqual(h.published.filter((status) => status.kind === "downloading").map((status) => status.pct), [0, 25]);
});

test("a new check supersedes the pending update", async () => {
  const h = harness({ checks: [view(), nothing()] });
  await h.check();
  assert.equal(h.controller.hasPending(), true);
  await h.check();
  assert.equal(h.controller.hasPending(), false);
  await h.install();
  assert.deepEqual(h.calls, []);
});

test("the public release status is asked for the native platform", () => {
  assert.ok(releaseStatusUrl("windows").endsWith("?platform=windows"));
  assert.ok(releaseStatusUrl("darwin").endsWith("?platform=darwin"));
});
