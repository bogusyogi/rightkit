import { test } from "node:test";
import assert from "node:assert/strict";
import { isSafeLinkDestination, referencePresentation } from "../dist/components/workbench/references/referencePresentation.js";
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
const provenance = { source: "test", createdAt: "2026-07-20T00:00:00Z", trust: "user" };
const external = { id: "ext-1", kind: "external_link", destination: "https://example.com/page", provenance, actions: ["open"] };
test("javascript:, vbscript: and file: links are inert and flagged", () => {
  for (const destination of ["javascript:alert(1)", "vbscript:msgbox(1)", "file:///etc/passwd"]) {
    assert.equal(isSafeLinkDestination({ ...external, destination }), false, destination);
  }
});
test("an unsafe repository destination is inert", () => {
  assert.equal(isSafeLinkDestination({ ...external, kind: "repository", destination: "javascript:alert(1)", filename: "not/a-repo" }), false);
});
test("an error or an unsafe scheme comes before any clickable form", () => {
  const unsafe = { ...external, destination: "javascript:alert(1)" };
  assert.deepEqual(referencePresentation({ ...unsafe, error: "missing" }, true), { kind: "error" });
  assert.deepEqual(referencePresentation(unsafe, true), { kind: "unsafe" });
  assert.deepEqual(referencePresentation(unsafe, false), { kind: "unsafe" });
});
test("a safe reference opens directly, through its handler, or not at all", () => {
  const file = { ...external, kind: "workspace_file", destination: "/tmp/foo.txt", actions: ["open", "preview"] };
  assert.deepEqual(referencePresentation(external, false), { kind: "external" });
  assert.deepEqual(referencePresentation(external, true), { kind: "action", action: "open" });
  assert.deepEqual(referencePresentation(file, true), { kind: "action", action: "preview" });
  assert.deepEqual(referencePresentation(file, false), { kind: "plain" });
  assert.deepEqual(referencePresentation({ ...file, actions: undefined }, true), { kind: "plain" });
  assert.deepEqual(referencePresentation({ ...file, kind: "skill" }, true), { kind: "skill" });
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
test("a reference to another host without a scheme is refused", () => {
  for (const href of ["//host/path", "/\\host/path", "\\\\host\\share"]) {
    assert.equal(sanitizeHref(href), null, href);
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
