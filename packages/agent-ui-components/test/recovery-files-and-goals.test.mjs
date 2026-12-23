import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { RecoveryScreen } from "../dist/components/connection/recovery/RecoveryScreen.js";
import FilesPanel from "../dist/components/panels/FilesPanel.js";

const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const noop = () => {};

test("an unreachable remote offers retry, local and remote", () => {
  const html = render(RecoveryScreen, { variant: "remote-unreachable", hostLabel: "Build host", onRetry: noop, onChooseRemote: noop });
  for (const pattern of [/retry connection/i, /use local/i, /use remote/i]) assert.match(html, pattern);
});

const files = (props) => render(FilesPanel, { onClose: noop, ...props });

test("a loading file tree says so", () => {
  has(files({ status: "loading" }), 'data-testid="files-status-loading"', 'role="status"', "Loading workspace");
});

test("an unavailable workspace offers no retry without a handler", () => {
  const html = files({ status: "unavailable" });
  has(html, 'data-testid="files-status-unavailable"', "Workspace unavailable");
  lacks(html, ">Retry<");
});

test("an empty workspace says it is empty", () => {
  has(files({ status: "ready", workspaceRoot: "/work/empty", entries: [] }), "Workspace is empty", "/work/empty");
});
