// A file that fails to open does not change the document name.
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DocxEditor } from "../src/upstream/eigenpal-docx-editor-react/hostToolbar";
import { pause, wordFile } from "./wordFile";

afterEach(cleanup);

describe("opening a file", () => {
  it("leaves the document name alone when the file cannot be parsed", async () => {
    const onDocumentNameChange = vi.fn();
    const { container } = render(
      <DocxEditor documentBuffer={await wordFile({ body: "" })} onDocumentNameChange={onDocumentNameChange} />,
    );
    await pause(300);
    const input = container.querySelector<HTMLInputElement>('input[type="file"][accept*=".docx"]')!;
    expect(input).not.toBeNull();
    const broken = new File([new Uint8Array([1, 2, 3])], "broken.docx");
    fireEvent.change(input, { target: { files: [broken] } });
    await pause(300);
    expect(onDocumentNameChange).not.toHaveBeenCalled();
  });
});
