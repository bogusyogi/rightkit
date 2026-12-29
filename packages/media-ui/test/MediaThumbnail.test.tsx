// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { MediaThumbnail } from "../src/MediaThumbnail.js";

afterEach(cleanup);

describe("MediaThumbnail", () => {
  it("recovers from a failed poster when the poster URL changes", () => {
    const view = render(<MediaThumbnail src="/clip.mp4" kind="video" poster="/broken.jpg" />);
    const broken = view.container.querySelector("img");
    expect(broken).not.toBeNull();
    fireEvent.error(broken!);
    expect(view.container.querySelector("img")).toBeNull();
    expect(view.container.textContent).toContain("Preview unavailable");

    view.rerender(<MediaThumbnail src="/clip.mp4" kind="video" poster="/valid.jpg" />);
    const recovered = view.container.querySelector("img");
    expect(recovered).not.toBeNull();
    expect(recovered?.getAttribute("src")).toBe("/valid.jpg");
  });

  it("updates video currentTime when frameAt changes after metadata loads, including back to 0", () => {
    const view = render(<MediaThumbnail src="/clip.mp4" kind="video" frameAt={2} />);
    const video = view.container.querySelector("video") as HTMLVideoElement;
    expect(video).not.toBeNull();
    Object.defineProperty(video, "duration", { configurable: true, value: 10 });
    fireEvent.loadedMetadata(video);
    expect(video.currentTime).toBe(2);

    view.rerender(<MediaThumbnail src="/clip.mp4" kind="video" frameAt={6.5} />);
    expect(video.currentTime).toBe(6.5);

    view.rerender(<MediaThumbnail src="/clip.mp4" kind="video" frameAt={0} />);
    expect(video.currentTime).toBe(0);
  });
});
