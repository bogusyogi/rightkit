// Ctrl/Cmd+Enter accepts a result that is there, never the empty text of one still being made.
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ResponsePreview,
  createMockResponse,
} from "../src/upstream/eigenpal-docx-editor-react/components/ResponsePreview";

afterEach(cleanup);

const pressAccept = () => fireEvent.keyDown(document, { key: "Enter", ctrlKey: true });

const preview = (state: { response: ReturnType<typeof createMockResponse> | null; isLoading: boolean; error?: string }) => {
  const onAccept = vi.fn();
  render(
    <ResponsePreview
      originalText="old"
      action={"rewrite" as never}
      onAccept={onAccept}
      onReject={vi.fn()}
      onRetry={vi.fn()}
      {...state}
    />,
  );
  return onAccept;
};

describe("ResponsePreview keys", () => {
  it("accepts nothing while the result is being made or has failed", () => {
    const loading = preview({ response: null, isLoading: true });
    pressAccept();
    expect(loading).not.toHaveBeenCalled();
    cleanup();
    const failed = preview({ response: null, isLoading: false, error: "no" });
    pressAccept();
    expect(failed).not.toHaveBeenCalled();
  });

  it("accepts a result that is there", () => {
    const ready = preview({ response: createMockResponse("new"), isLoading: false });
    pressAccept();
    expect(ready).toHaveBeenCalledWith("new");
  });
});
