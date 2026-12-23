import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useWebhookTriggersRuntime } from "@rightkit/agent-ui-core/hooks/runtime/useWebhookTriggersRuntime";

const config = { url: "http://127.0.0.1:5057", token: "fake-token" };
const trigger = {
  id: "repo-review",
  provider: "github",
  workspaceRoot: "/workspace/repo",
  prompt: "Review the incoming pull request.",
  title: "Repository review",
  enabled: true,
};

let realFetch;
let calls;

beforeEach(() => {
  realFetch = globalThis.fetch;
  calls = [];
  globalThis.fetch = async (input, init) => {
    const request = new Request(input, init);
    const text = await request.text();
    const path = new URL(request.url).pathname;
    calls.push({ method: request.method, path, body: text ? JSON.parse(text) : undefined });
    if (request.method !== "GET") return Response.json(trigger);
    return Response.json(path === "/triggers" ? { triggers: [trigger] } : { deliveries: [] });
  };
});

afterEach(() => {
  globalThis.fetch = realFetch;
});

function drive(...steps) {
  const statuses = [];
  let api;
  renderToStaticMarkup(createElement(function Probe() {
    const [index, setIndex] = useState(0);
    api = useWebhookTriggersRuntime({
      config,
      runtimeWorkspace: "/workspace/repo",
      onStatus: (status) => statuses.push(status),
      formatError: (_error, fallback) => fallback,
    });
    if (index < steps.length) {
      steps[index](api);
      setIndex(index + 1);
    }
    return null;
  }));
  return { api, statuses };
}

const writes = () => calls.filter((call) => call.method !== "GET");

test("a refresh reads the triggers and their delivery audit together", async () => {
  const result = await drive().api.refreshWebhookTriggers();
  assert.deepEqual(calls.map((call) => call.path).sort(), ["/triggers", "/triggers/audit"]);
  assert.deepEqual(result.triggers, [trigger]);
});

test("an edit that leaves the secret blank does not overwrite the secret binding", async () => {
  let saved;
  const { statuses } = drive(
    (api) => api.editWebhookTriggerDraft(trigger),
    (api) => {
      saved = api.saveWebhookTriggerDraft();
    },
  );
  await saved;
  assert.deepEqual(writes().map((call) => [call.method, call.path]), [["PATCH", "/triggers/repo-review"]]);
  assert.equal("secretEnv" in writes()[0].body, false);
  assert.ok(statuses.includes("Webhook trigger updated"));
});

test("triggers are created, toggled and deleted through the daemon", async () => {
  const { api } = drive();
  await api.saveWebhookTriggerDraft();
  await api.setWebhookTriggerEnabled("repo-review", false);
  await api.removeWebhookTrigger("repo-review");
  assert.deepEqual(writes().map((call) => [call.method, call.path]), [
    ["POST", "/triggers"],
    ["PATCH", "/triggers/repo-review"],
    ["DELETE", "/triggers/repo-review"],
  ]);
  const created = writes()[0].body;
  assert.deepEqual(
    [created.provider, created.workspaceRoot, created.secretEnv, created.enabled],
    ["github", "/workspace/repo", "RIGHTKIT_WEBHOOK_SECRET", true],
  );
  assert.deepEqual(writes()[1].body, { enabled: false });
});

test("a new trigger without a secret variable name is not created", () => {
  const { api } = drive(
    (value) => value.patchWebhookTriggerDraft({ secretEnv: "" }),
    (value) => void value.saveWebhookTriggerDraft(),
  );
  assert.deepEqual(calls, []);
  assert.equal(api.webhookTriggerError, "A secret environment-variable name is required.");
});
