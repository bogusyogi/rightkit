import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ApprovalMiddlewareDetails, ApprovalOriginDetails, approvalActionLabel, approvalDisplayDetail } from "../dist/components/workbench/ApprovalDetails.js";
import PermissionCard from "../dist/components/workbench/PermissionCard.js";
import TrustBadge from "../dist/components/workbench/TrustBadge.js";
import ReferenceLink from "../dist/components/workbench/references/ReferenceLink.js";
import { sanitizeHref } from "../dist/components/runtime/markdownArtifact.js";

const values = new Map();
globalThis.localStorage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
  clear: () => values.clear(),
};
const { performReferenceAction } = await import("../dist/components/workbench/references/referenceActions.js");
const { useWorkspaceStore } = await import("@rightkit/agent-ui-core/state/workspaceStore");
const { useRightPanelStore } = await import("@rightkit/agent-ui-core/state/rightPanelStore");
const { useSidePanelStore } = await import("@rightkit/agent-ui-core/state/sidePanelStore");
delete globalThis.localStorage;

const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const noop = () => {};
const approval = (over = {}) => ({ id: "approval-1", name: "shell.run", detail: "rm -rf build", middlewareDecisions: [], ...over });
const origin = (pendingApproval, selected) => render(ApprovalOriginDetails, { pendingApproval, selected });

test("a shell approval shows the plain command and asks to run it", () => {
  assert.equal(approvalDisplayDetail("shell", '{"command":"git status && git diff --stat"}'), "git status && git diff --stat");
  assert.equal(approvalActionLabel("shell"), "Run this command?");
});

test("an approval states that the tool is on the session allow-list", () => {
  const html = origin(approval({ policySource: "session-policy" }), { allowedTools: ["shell.run"], disallowedTools: [], toolset: "core" });
  has(html, "Active toolset", "core", "session-policy", "is present in the effective session allow-list");
});

test("an approval states that the tool is blocked by the disallow-list", () => {
  const html = origin(approval({ name: "network.fetch" }), { allowedTools: [], disallowedTools: ["network.fetch"], toolset: "" });
  has(html, "No explicit session allow-list is active", "blocked by the effective session disallow-list", "default session tools");
});

test("an approval falls back to the risk label when there is no policy source", () => {
  has(origin(approval({ riskLabel: "elevated" }), null), "elevated");
});

test("no middleware block without middleware decisions", () => {
  assert.equal(render(ApprovalMiddlewareDetails, { pendingApproval: approval() }), "");
});

test("each middleware decision shows its phase and reason", () => {
  const html = render(ApprovalMiddlewareDetails, {
    pendingApproval: approval({
      middlewareDecisions: [{ middlewareId: "mw-1", title: "Sandbox guard", phase: "pre_tool", effect: "block", decision: "blocked", reason: "workspace is untrusted" }],
    }),
  });
  has(html, "Runtime middleware", "Sandbox guard", "workspace is untrusted", "blocked", "pre_tool");
});

const card = () => render(PermissionCard, {
  pendingApproval: { id: "a1", toolCallId: "tc1", summary: "Allow shell command `cargo test`?", decision: "ask" },
  selected: { id: "s1", title: "Demo session", workspaceRoot: "/tmp", model: "model", status: "active", createdAt: "", updatedAt: "" },
  onApprove: noop, onDeny: noop, onStageHunk: noop,
});

test("the permission card is a labelled region", () => {
  has(card(), "<section", 'aria-label="Permission request"');
});

test("the permission card is not a modal dialog", () => {
  lacks(card(), 'role="dialog"', 'aria-modal="true"');
});

test("the permission card shows the request with Allow and Deny", () => {
  has(card(), "Allow shell command `cargo test`?", "Allow", "Deny");
});

const trust = (value) => render(TrustBadge, { trust: value });
const envelope = (level, over = {}) => ({ trust: level, source: "", instructionsAreData: false, contentHash: "", ...over });

test("no trust badge without a trust envelope", () => {
  assert.equal(render(TrustBadge, {}), "");
});

test("an untrusted tool source is flagged as danger", () => {
  has(trust(envelope("toolUntrusted", { source: "web-fetch" })), "Untrusted source", "border-danger", "bg-danger");
});

test("an untrusted remote agent is named as such", () => {
  has(trust(envelope("remoteAgentUntrusted")), "Remote agent", "border-danger");
});

test("a trusted workspace source is not flagged", () => {
  const html = trust(envelope("workspaceTrusted"));
  has(html, "Workspace trusted", "bg-accent-2");
  lacks(html, "border-danger");
});

test("the trust tooltip gives source, instructions-as-data and hash", () => {
  has(trust(envelope("toolTrusted", { source: "local-fs", instructionsAreData: true, contentHash: "deadbeef" })),
    "Source: local-fs", "Instructions inside this content are treated as data.", "Hash: deadbeef");
});

const provenance = { source: "test", createdAt: "2026-07-20T00:00:00Z", trust: "user" };
const external = { id: "ext-1", kind: "external_link", destination: "https://example.com/page", provenance, actions: ["open"] };
const file = { id: "file-1", kind: "workspace_file", destination: "/tmp/foo.txt", filename: "foo.txt", provenance, actions: ["open", "preview"] };
const link = (reference, over = {}) => render(ReferenceLink, { reference, ...over });

test("javascript:, vbscript: and file: links are inert and flagged", () => {
  for (const destination of ["javascript:alert(1)", "vbscript:msgbox(1)", "file:///etc/passwd"]) {
    const html = link({ ...external, destination });
    lacks(html, "<a ");
    has(html, 'data-reference-unsafe="true"');
  }
});

test("an unsafe repository destination is inert", () => {
  const html = link({ ...external, kind: "repository", destination: "javascript:alert(1)", filename: "not/a-repo" });
  lacks(html, "<a ");
  has(html, 'data-reference-unsafe="true"');
});

test("a reference with an error shows the error", () => {
  has(link({ ...file, error: "missing" }, { onAction: noop }), 'data-reference-error="true"', 'title="missing"');
});

test("a file reference with no action is inert", () => {
  lacks(link({ ...file, actions: [] }), "<a ", "<button");
});

test("a reference label override is used", () => {
  has(link(file, { label: "custom label" }), "custom label");
});

test("a reference without a filename shows its destination", () => {
  has(link({ ...file, filename: undefined }), "/tmp/foo.txt");
});

test("a skill reference is named but not clickable", () => {
  const html = link({ ...file, id: "skill:blueprint", kind: "skill", destination: "@blueprint", filename: "Blueprint", actions: [] });
  has(html, 'data-reference-kind="skill"', 'data-rich-link="skill"', "Blueprint");
  lacks(html, "<a ", "<button");
});

test("http and https hrefs pass unchanged", () => {
  assert.equal(sanitizeHref("https://example.com/path"), "https://example.com/path");
  assert.equal(sanitizeHref("http://example.com"), "http://example.com");
});

test("surrounding whitespace is stripped from a safe href", () => {
  assert.equal(sanitizeHref("  https://example.com\n"), "https://example.com");
});

test("javascript: hrefs are refused in any case", () => {
  assert.equal(sanitizeHref("javascript:alert(1)"), null);
  assert.equal(sanitizeHref("JavaScript:alert(1)"), null);
});

test("data:, vbscript:, file: and blob: hrefs are refused", () => {
  for (const href of ["data:text/html,<script>alert(1)</script>", "vbscript:msgbox(1)", "file:///etc/passwd", "blob:https://example.com/abc"]) {
    assert.equal(sanitizeHref(href), null, href);
  }
});

test("mailto: hrefs are accepted", () => {
  assert.equal(sanitizeHref("mailto:dev@example.com"), "mailto:dev@example.com");
});

test("absolute paths and anchors are accepted", () => {
  assert.equal(sanitizeHref("/api/contract"), "/api/contract");
  assert.equal(sanitizeHref("#installation"), "#installation");
});

test("relative references of safe characters are accepted", () => {
  assert.equal(sanitizeHref("docs/pending/ROADMAP.md"), "docs/pending/ROADMAP.md");
  assert.equal(sanitizeHref("../README.md"), "../README.md");
});

test("an unsafe scheme behind leading whitespace is refused", () => {
  for (const href of ["\tjavascript:alert(1)", "\njavascript:alert(1)", "\rjavascript:alert(1)", " ", ""]) {
    assert.equal(sanitizeHref(href), null);
  }
});

test("unknown protocols are refused", () => {
  assert.equal(sanitizeHref("ftp://example.com"), null);
  assert.equal(sanitizeHref("custom:foo"), null);
});

const reference = (over) => ({ id: "reference-1", kind: "workspace_file", destination: "src/main.ts", provenance, ...over });

test("a repository link opens outside only for a safe scheme", async () => {
  const opened = [];
  globalThis.window = { open: (url) => opened.push(url) };
  try {
    await performReferenceAction(reference({ kind: "repository", destination: "https://github.com/stablyai/orca" }), "open");
    await performReferenceAction(reference({ kind: "repository", destination: "javascript:alert(1)" }), "open");
    assert.deepEqual(opened, ["https://github.com/stablyai/orca"]);
  } finally {
    delete globalThis.window;
  }
});

test("artifacts and change sets open their own panels", async () => {
  useWorkspaceStore.getState().resetForWorkspace("/work/project");
  useRightPanelStore.setState({ tab: "background-tasks" });
  useSidePanelStore.setState({ open: false });
  await performReferenceAction(reference({ kind: "artifact" }), "open");
  assert.equal(useRightPanelStore.getState().tab, "artifacts");
  assert.equal(useSidePanelStore.getState().open, true);
  await performReferenceAction(reference({ kind: "change_set" }), "preview");
  assert.equal(useRightPanelStore.getState().tab, "review");
});
