import { describe, expect, it } from "vitest";
import remarkParse from "remark-parse";
import remarkSmartypants from "remark-smartypants";
import { unified } from "unified";
import { parseToTree } from "../src/parseMarkdown.js";
import { remarkDefListAbbr } from "../src/remarkDefListAbbr.js";
import { remarkSmartQuotes } from "../src/remarkSmartQuotes.js";

const run = (plugin: unknown, source: string) => {
  const processor = unified().use(remarkParse).use(plugin as never);
  return processor.runSync(processor.parse(source));
};

const paragraphs = (count: number) =>
  Array.from({ length: count }, (_, i) => `Paragraph ${i} of a plain document, with nothing to replace in it.\n\n`).join("");

describe("smart quotes", () => {
  it.each([
    "I don't know, it's Ann's and the dogs' bowl.",
    `"Quoted," she said, "'twice' over."`,
    "In the '80s, 'most' of rock 'n' roll -- all of it --- was loud...",
    "Wait . . . what? ``Old`` ''marks''",
    "A `code`'s end, a '`code`' and *it*'s [don't](x) here",
    "- it's one\n- \"two\"\n\n> don't -- quote\n\n# Ann's \"title\"",
    "l'été, 5'10, O'Brien's, 'tis",
    "    it's code\n\n`it's` stays",
  ])("gives remark-smartypants' result: %s", (source) => {
    expect(run(remarkSmartQuotes, source)).toEqual(run(remarkSmartypants, source));
  });
});

describe("definition lists", () => {
  it("are found after a run of plain paragraphs, and end where they did", () => {
    const tree = parseToTree(`${paragraphs(3)}Term\n\n: Detail\n\nAfter\n\nMore`);
    expect(tree.children.map((n) => n.type as string)).toEqual(["descriptionList", "paragraph", "paragraph"]);
  });

  it("read each paragraph a fixed number of times, however long the document is", () => {
    let reads = 0;
    const children = Array.from({ length: 1000 }, (_, i) => ({
      type: "paragraph",
      get children() {
        reads += 1;
        return [{ type: "text", value: `Paragraph ${i}` }];
      },
    }));
    remarkDefListAbbr()({ type: "root", children } as never);
    expect(reads).toBeLessThan(10 * children.length);
  });
});
