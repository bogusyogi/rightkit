import { expect, it } from "vitest";
import { formatMarkdownTables } from "../src/documents/markdown/markdownTools";

it("leaves an escaped pipe inside its cell", () => {
  const table = "| x | y |\n| --- | --- |\n| 1 | a \\| b |";
  expect(formatMarkdownTables(table)).toBe(
    "| x   | y      |\n| --- | ------ |\n| 1   | a \\| b |",
  );
});

it("does not touch a table written inside a code block", () => {
  const source = "```text\n|a|b|\n|---|---|\n|1|2|\n```";
  expect(formatMarkdownTables(source)).toBe(source);
});
