import { BracketsSquare } from "@phosphor-icons/react/dist/icons/BracketsSquare";
import { Code } from "@phosphor-icons/react/dist/icons/Code";
import { CodeBlock } from "@phosphor-icons/react/dist/icons/CodeBlock";
import { Highlighter } from "@phosphor-icons/react/dist/icons/Highlighter";
import { Image } from "@phosphor-icons/react/dist/icons/Image";
import { Link } from "@phosphor-icons/react/dist/icons/Link";
import { ListBullets } from "@phosphor-icons/react/dist/icons/ListBullets";
import { ListChecks } from "@phosphor-icons/react/dist/icons/ListChecks";
import { ListDashes } from "@phosphor-icons/react/dist/icons/ListDashes";
import { ListNumbers } from "@phosphor-icons/react/dist/icons/ListNumbers";
import { Minus } from "@phosphor-icons/react/dist/icons/Minus";
import { Quotes } from "@phosphor-icons/react/dist/icons/Quotes";
import { Rows } from "@phosphor-icons/react/dist/icons/Rows";
import { Table } from "@phosphor-icons/react/dist/icons/Table";
import { TBtn, Sep, Group, Dropdown, Item } from "@rightkit/document-core/documents/toolbarPrimitives";
import { DIAGRAM_TEMPLATES, insertTableTemplate, mermaidBlock } from "@rightkit/markdown-editor/documents/markdown/markdownTools";
import { shortcutLabel } from "@rightkit/document-core/platform";

const HEADINGS = [
  { label: "Paragraph", level: 0 },
  { label: "Heading 1", level: 1 },
  { label: "Heading 2", level: 2 },
  { label: "Heading 3", level: 3 },
  { label: "Heading 4", level: 4 },
  { label: "Heading 5", level: 5 },
  { label: "Heading 6", level: 6 },
];

export function MarkdownSourceToolbar({
  setHeading,
  wrapInline,
  linePrefix,
  openLink,
  insertBlock,
  formatTables,
}: {
  setHeading: (level: number) => void;
  wrapInline: (before: string, after: string) => void;
  linePrefix: (prefix: string) => void;
  openLink: (prefix: "[" | "![") => void;
  insertBlock: (block: string, caretOffset?: number) => void;
  formatTables: () => void;
}) {
  return (
    <>
      <Dropdown label="Heading" title="Paragraph style" minWidth={92} panelWidth={130}>
        {(close) =>
          HEADINGS.map((h) => (
            <Item
              key={h.level}
              onRun={() => {
                setHeading(h.level);
                close();
              }}
            >
              {h.label}
            </Item>
          ))
        }
      </Dropdown>
      <Sep />
      <Group>
        <TBtn
          label="B"
          title={`Bold (${shortcutLabel("mod+b")})`}
          bold
          onRun={() => wrapInline("**", "**")}
        />
        <TBtn
          label="I"
          title={`Italic (${shortcutLabel("mod+i")})`}
          italic
          onRun={() => wrapInline("*", "*")}
        />
        <TBtn label="S" title="Strikethrough" strike onRun={() => wrapInline("~~", "~~")} />
        <TBtn label={<Highlighter size={16} aria-hidden="true" />} title="Highlight" onRun={() => wrapInline("==", "==")} />
        <TBtn label={<Code size={16} aria-hidden="true" />} title="Inline code" onRun={() => wrapInline("`", "`")} />
      </Group>
      <Sep />
      <Group>
        <TBtn label={<ListBullets size={16} aria-hidden="true" />} title="Bulleted list" onRun={() => linePrefix("- ")} />
        <TBtn label={<ListNumbers size={16} aria-hidden="true" />} title="Numbered list" onRun={() => linePrefix("1. ")} />
        <TBtn label={<ListChecks size={16} aria-hidden="true" />} title="Task list" onRun={() => linePrefix("- [ ] ")} />
        <TBtn label={<Quotes size={16} aria-hidden="true" />} title="Blockquote" onRun={() => linePrefix("> ")} />
      </Group>
      <Sep />
      <Group>
        <TBtn
          label={<Link size={16} aria-hidden="true" />}
          title={`Link (${shortcutLabel("mod+k")})`}
          onRun={() => openLink("[")}
        />
        <TBtn label={<BracketsSquare size={16} aria-hidden="true" />} title="Wiki link" onRun={() => wrapInline("[[", "]]")} />
        <TBtn label={<Image size={16} aria-hidden="true" />} title="Image" onRun={() => openLink("![")} />
      </Group>
      <Sep />
      <Group>
        <TBtn
          label={<Table size={16} aria-hidden="true" />}
          title="Insert table"
          onRun={() => {
            const table = insertTableTemplate(3, 3);
            insertBlock(table, table.length);
          }}
        />
        <TBtn label={<Rows size={16} aria-hidden="true" />} title="Format tables" onRun={formatTables} />
        <TBtn label={<Minus size={16} aria-hidden="true" />} title="Horizontal rule" onRun={() => insertBlock("---\n")} />
        <TBtn
          label={<CodeBlock size={16} aria-hidden="true" />}
          title="Code block"
          onRun={() => insertBlock("```\n\n```\n", 4)}
        />
      </Group>
      <Sep />
      <Group>
        <TBtn
          label={<ListDashes size={16} aria-hidden="true" />}
          title="Insert table of contents"
          onRun={() => insertBlock("[toc]\n\n")}
        />
        <Dropdown label="Diagram" title="Insert Mermaid diagram" minWidth={84} panelWidth={158}>
          {(close) =>
            DIAGRAM_TEMPLATES.map((template) => (
              <Item
                key={template.label}
                onRun={() => {
                  insertBlock(mermaidBlock(template.code));
                  close();
                }}
              >
                {template.label}
              </Item>
            ))
          }
        </Dropdown>
      </Group>
    </>
  );
}
