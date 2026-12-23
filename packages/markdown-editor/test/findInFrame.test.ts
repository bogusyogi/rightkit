import { describe, expect, it } from "vitest";
import { FIND_COMPUTE_SOURCE } from "@rightkit/document-core/documents/findCompute";
import { mdxBridgeScript } from "../src/documents/mdx/mdxBridgeScript.js";
import { postMdxFindQuery } from "../src/documents/mdx/mdxProtocol.js";

describe("find inside the preview frame", () => {
  it("tells the frame whether the query is a regular expression", () => {
    const sent: { regex: boolean }[] = [];
    const iframe = { contentWindow: { postMessage: (data: { regex: boolean }) => sent.push(data) } } as unknown as HTMLIFrameElement;
    postMdxFindQuery(iframe, "s", 1, "a+", { matchCase: false, wholeWord: false, regex: true });
    postMdxFindQuery(iframe, "s", 2, "a+", { matchCase: false, wholeWord: false });
    expect(sent.map((message) => message.regex)).toEqual([true, false]);
  });

  it("the frame's script carries the shared find engine and reads that option", () => {
    const script = mdxBridgeScript("sid");
    expect(script).toContain(FIND_COMPUTE_SOURCE);
    expect(script).toContain("regex: data.regex === true");
    expect(script).not.toContain("__VR_FIND_COMPUTE__");
  });
});
