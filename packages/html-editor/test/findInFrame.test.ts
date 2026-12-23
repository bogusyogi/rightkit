import { describe, expect, it } from "vitest";
import { FIND_COMPUTE_SOURCE } from "@rightkit/document-core/documents/findCompute";
import { bridgeScript } from "../src/documents/html/htmlBridgeScript.js";
import { postInteractiveFindQuery } from "../src/documents/html/htmlInteractiveProtocol.js";

describe("find inside the preview frame", () => {
  it("tells the frame whether the query is a regular expression", () => {
    const sent: { regex: boolean }[] = [];
    const iframe = { contentWindow: { postMessage: (data: { regex: boolean }) => sent.push(data) } } as unknown as HTMLIFrameElement;
    postInteractiveFindQuery(iframe, "s", 1, "a+", { matchCase: false, wholeWord: false, regex: true });
    postInteractiveFindQuery(iframe, "s", 2, "a+", { matchCase: false, wholeWord: false });
    expect(sent.map((message) => message.regex)).toEqual([true, false]);
  });

  it("the frame's script carries the shared find engine and reads that option", () => {
    const script = bridgeScript("sid");
    expect(script).toContain(FIND_COMPUTE_SOURCE);
    expect(script).toContain("regex: data.regex === true");
    expect(script).not.toContain("__VR_FIND_COMPUTE__");
  });
});
