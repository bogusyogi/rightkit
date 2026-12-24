import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { JSDOM } from "jsdom";

const page = new JSDOM("<!doctype html><body><main></main></body>");
Object.assign(globalThis, { window: page.window, document: page.window.document, IS_REACT_ACT_ENVIRONMENT: true });

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useFileTranscription } = await import("../../src/transcribe/useFileTranscription");

let close = () => {};
afterEach(() => close());

async function mount(useHook: () => void) {
  const root = createRoot(page.window.document.querySelector("main")!);
  close = () => act(() => root.unmount());
  await act(async () => root.render(createElement(function Host() {
    useHook();
    return null;
  })));
}
const wait = (ms = 0) => act(async () => void (await new Promise((done) => setTimeout(done, ms))));

test("a save that fails says so, until one works", async () => {
  let full = true;
  const port = {
    onDragDrop: async () => () => {},
    pickSavePath: async () => "out.txt",
    writeText: async () => {
      if (full) throw new Error("the disk is full");
    },
  };
  let model!: ReturnType<typeof useFileTranscription>;
  await mount(() => {
    model = useFileTranscription(port as never, { copyFailedMessage: String });
  });
  await act(async () => model.saveAs("txt", "words"));
  assert.match(model.error, /the disk is full/);
  full = false;
  await act(async () => model.saveAs("txt", "words"));
  assert.equal(model.error, "");
});
