// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { usePdfSavePlan } from "../src/documents/pdf/usePdfSavePlan";

const mocks = vi.hoisted(() => ({
  prepareAndVerify: vi.fn(),
  getDocument: vi.fn(),
  logError: vi.fn(),
  logEvent: vi.fn(),
}));

vi.mock("pdfjs-dist", async (importOriginal) => ({
  ...(await importOriginal<typeof import("pdfjs-dist")>()),
  getDocument: mocks.getDocument,
}));
vi.mock("../src/documents/pdf/pdfSave", () => ({ prepareAndVerifyPdfSave: mocks.prepareAndVerify }));
vi.mock("../src/documents/pdf/pdfBridge", () => ({
  preparePdfSave: vi.fn(),
  commitPdfSave: vi.fn(),
}));
vi.mock("@rightkit/document-core/state/diagnostics", () => ({
  logError: mocks.logError,
  logEvent: mocks.logEvent,
}));

function taskFor(result: Promise<unknown>) {
  const task = { promise: result, destroyed: false, destroy: vi.fn(async () => undefined) };
  return task;
}

function setup({ dirty = false, checkpointed = true, setSaveLocked = vi.fn() } = {}) {
  const sourceCommand = {
    kind: "addText" as const,
    id: "saved-command",
    page: 1,
    anchor: { x: 10, y: 10 },
    text: "saved",
    appearance: {
      fontId: "Helvetica",
      family: "Helvetica",
      sizePt: 10,
      color: { r: 0, g: 0, b: 0, alpha: 1 },
    },
  };
  const editSession = {
    session: { sourceCommands: [sourceCommand] },
    resetForDocument: vi.fn(),
    checkpoint: vi.fn(),
    inspectPage: vi.fn(),
  };
  const pdfEditor = {
    dirty,
    saveBytes: vi.fn(async () => new Uint8Array([1, 2])),
    checkpointAnnotationSave: vi.fn(() => checkpointed),
    annotationStateToken: vi.fn(() => "annotation-token"),
    serializedAnnotationStateToken: vi.fn(() => "annotation-token"),
  };
  const refs = {
    pageGraphsRef: { current: new Map() },
    pageGraphsGenRef: { current: 0 },
    sourceShaRef: { current: "old-sha" },
    visibleRef: { current: new Set<number>() },
    renderedRef: { current: new Map() },
    renderPageRef: { current: vi.fn(async () => undefined) },
    previewSeqRef: { current: 0 },
    previewLoadingTaskRef: { current: null as ReturnType<typeof taskFor> | null },
    previewDocRef: { current: null as unknown },
    previewPagesRef: { current: new Set<number>() },
    pendingReloadRerenderPagesRef: { current: null },
  };
  let buildSavePlan: (() => Promise<any>) | null = null;
  const replaceDocument = vi.fn();
  const hook = renderHook(() =>
    usePdfSavePlan({
      documentPath: "/tmp/doc.pdf",
      url: "viewright-stream://pdf-token",
      editSession: editSession as any,
      pdfEditor: pdfEditor as any,
      handleCommitDraft: vi.fn(() => null),
      ...refs,
      replaceDocument,
      registerPdfSavePlan: (fn) => {
        buildSavePlan = fn;
      },
      setSaveLocked,
    }),
  );
  return {
    hook,
    editSession,
    pdfEditor,
    refs,
    replaceDocument,
    setSaveLocked,
    getPlan: () => buildSavePlan!(),
  };
}

describe("usePdfSavePlan commit lifecycle", () => {
  afterEach(cleanup);

  it("keeps newer annotation edits instead of replacing their document", async () => {
    let resolveCommit!: (result: { revision: { documentSha256: string } }) => void;
    const commit = vi.fn(
      () =>
        new Promise<{ revision: { documentSha256: string } }>((resolve) => {
          resolveCommit = resolve;
        }),
    );
    mocks.prepareAndVerify.mockResolvedValueOnce({
      commit,
      didCommit: vi.fn(async () => undefined),
    });
    const state = setup({ dirty: true, checkpointed: false });
    const plan = await state.getPlan();
    const commitPromise = plan.commit();
    await Promise.resolve();
    state.pdfEditor.annotationStateToken.mockReturnValue("newer-annotation-token");
    resolveCommit({ revision: { documentSha256: "new-sha" } });

    await act(async () => {
      await commitPromise;
    });

    expect(commit).toHaveBeenCalledOnce();
    expect(state.editSession.resetForDocument).not.toHaveBeenCalled();
    expect(state.replaceDocument).not.toHaveBeenCalled();
    await expect(state.getPlan()).rejects.toThrow(/reopen document/);
  });
});
