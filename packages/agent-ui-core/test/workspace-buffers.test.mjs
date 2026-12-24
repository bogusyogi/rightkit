import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import {
  __resetEditorBuffers,
  decideExternalChange,
  disposeEditorBuffer,
  getEditorBuffer,
  registerEditorBuffer,
  useEditorBufferStore,
} from "../dist/state/editorBufferStore.js";
import { normalizePath, pathBasename, pathJoin, pathParent, useWorkspaceStore } from "../dist/state/workspaceStore.js";

beforeEach(() => __resetEditorBuffers());

test("typed LF text takes CRLF only from a baseline that is all CRLF", () => {
  const typed = (baseline) => {
    registerEditorBuffer(baseline, "/repo", "a.txt", baseline);
    useEditorBufferStore.getState().updateContent(baseline, "x\ny");
    return getEditorBuffer(baseline).content;
  };
  assert.equal(typed("a\r\nb"), "x\r\ny");
  assert.equal(typed("a\r\nb\nc"), "x\ny");
  assert.equal(typed("a\nb"), "x\ny");
});

test("an edit to a file with mixed line ends keeps the end of every line it left alone", () => {
  const typed = (content) => {
    disposeEditorBuffer("mixed");
    registerEditorBuffer("mixed", "/repo", "a.txt", "a\r\nb\nc\r\nd");
    useEditorBufferStore.getState().updateContent("mixed", content);
    return getEditorBuffer("mixed").content;
  };
  assert.equal(typed("a\nb\nC\nd"), "a\r\nb\nC\r\nd");
  assert.equal(typed("a\nb\nnew\nc\nd"), "a\r\nb\nnew\r\nc\r\nd");
  assert.equal(typed("a\nb\nc\nd"), "a\r\nb\nc\r\nd");
});
test("a buffer keeps its draft and view state across tab changes and renames", () => {
  registerEditorBuffer("tab-1", "/repo", "src/a.ts");
  useEditorBufferStore.getState().updateContent("tab-1", "draft");
  useEditorBufferStore.getState().setViewState("tab-1", { cursorLine: 4, cursorColumn: 2, scrollTop: 80 });
  registerEditorBuffer("tab-1", "/repo", "src/b.ts");
  const buffer = getEditorBuffer("tab-1");
  assert.equal(buffer.filePath, "src/b.ts");
  assert.equal(buffer.content, "draft");
  assert.equal(buffer.dirty, true);
  assert.deepEqual(buffer.viewState, { cursorLine: 4, cursorColumn: 2, scrollTop: 80 });
});

test("hydrating gives a clean buffer and disposal is idempotent", () => {
  registerEditorBuffer("tab-1", "/repo", "src/a.ts");
  useEditorBufferStore.getState().hydrate("tab-1", {
    workspaceRoot: "/repo",
    path: "src/a.ts",
    kind: "file",
    fingerprint: "fp-1",
    content: "hello",
  });
  const buffer = getEditorBuffer("tab-1");
  assert.equal(buffer.content, "hello");
  assert.equal(buffer.baselineContent, "hello");
  assert.equal(buffer.loaded, true);
  assert.equal(buffer.dirty, false);
  assert.equal(buffer.fingerprint, "fp-1");
  disposeEditorBuffer("tab-1");
  disposeEditorBuffer("tab-1");
  assert.equal(getEditorBuffer("tab-1"), undefined);
});

test("an external change reloads a clean buffer and only flags a dirty one", () => {
  assert.equal(decideExternalChange("fp-1", "fp-1", false), "none");
  assert.equal(decideExternalChange(null, "fp-2", true), "none");
  assert.equal(decideExternalChange("fp-1", "fp-2", false), "reload");
  assert.equal(decideExternalChange("fp-1", "fp-2", true), "flag");
});

test("workspace paths are normalized, joined and split", () => {
  for (const [input, expected] of [["", ""], ["/", ""], ["\\foo\\bar", "foo/bar"], ["foo/bar/", "foo/bar"], ["/foo/bar/", "foo/bar"]]) {
    assert.equal(normalizePath(input), expected);
  }
  assert.equal(pathJoin("", "foo"), "foo");
  assert.equal(pathJoin("foo", "bar"), "foo/bar");
  assert.equal(pathJoin("foo/", "/bar"), "foo/bar");
  assert.equal(pathJoin("foo", ""), "foo");
  assert.equal(pathParent("foo/bar/baz"), "foo/bar");
  assert.equal(pathParent("baz"), "");
  assert.equal(pathBasename("foo/bar/baz"), "baz");
  assert.equal(pathBasename(""), "");
});

test("expanded paths are remembered, toggled and reset with the workspace root", () => {
  const store = () => useWorkspaceStore.getState();
  store().resetForWorkspace("/a");
  store().rememberPath("foo", [{ name: "bar", path: "foo/bar", kind: "file" }], false);
  assert.equal(store().expanded.foo.entries.length, 1);
  store().forgetPath("foo");
  assert.equal(store().expanded.foo, undefined);
  store().toggleExpanded("x");
  assert.ok(store().expanded.x);
  store().toggleExpanded("x");
  assert.equal(store().expanded.x, undefined);
  store().rememberPath("x", [], false);
  const token = store().scrollToken;
  store().resetForWorkspace("/b");
  assert.equal(store().workspaceRoot, "/b");
  assert.equal(store().expanded.x, undefined);
  assert.ok(store().scrollToken > token);
});
