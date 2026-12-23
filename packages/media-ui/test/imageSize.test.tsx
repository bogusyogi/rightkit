// @vitest-environment jsdom
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { ImageViewer } from "../src/image/ImageViewer";

beforeAll(() => {
  class Observer {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  vi.stubGlobal("ResizeObserver", Observer);
});

afterEach(cleanup);

it("shows a decoded picture at its natural size and reports that size", async () => {
  const onImageSize = vi.fn();
  const { container } = render(<ImageViewer path="/pics/pic.png" src="pic.png" onImageSize={onImageSize} />);
  const picture = container.querySelector<HTMLImageElement>("[data-rk-image-printable]");
  if (!picture) throw new Error("no picture in the viewer");
  expect(onImageSize).not.toHaveBeenCalled();
  // jsdom loads no pictures: this is what the browser reports once it has decoded one.
  Object.defineProperties(picture, { naturalWidth: { value: 320 }, naturalHeight: { value: 200 } });
  await act(async () => fireEvent.load(picture));
  expect(onImageSize).toHaveBeenCalledExactlyOnceWith({ width: 320, height: 200 });
  expect([picture.style.width, picture.style.height]).toEqual(["320px", "200px"]);
});
