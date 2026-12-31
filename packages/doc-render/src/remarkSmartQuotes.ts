import type { Node, Root } from "mdast";
import remarkSmartypants from "remark-smartypants";

// remark-smartypants puts the whole document through a natural-language parser, then each text node
// through another. That was half the time to open a Markdown file. Its rules look only at a mark's
// neighbours, so a block needs that parser only when it has a mark the rules can change in more than
// one way.

/** The node types whose children are text and inline marks, as remark-smartypants has them. */
const BLOCKS = new Set(["paragraph", "heading", "tableCell", "descriptionTerm", "descriptionDetails"]);
/** Dashes, dots and doubled marks that the rules replace. A loose test: a miss would change the text. */
const OTHER_MARKS = /--|``|''|\.\s*\./;
const LETTER_OR_DIGIT = /[\p{L}\p{N}]/u;

type Literal = Node & { value: string };
type Parent = Node & { children: Node[] };

const isLiteral = (node: Node): node is Literal => node.type === "text" || node.type === "inlineCode";
const isParent = (node: Node): node is Parent => Array.isArray((node as Parent).children);

function literalsOf(node: Node, out: Literal[]): Literal[] {
  if (isLiteral(node)) out.push(node);
  else if (isParent(node)) for (const child of node.children) literalsOf(child, out);
  return out;
}

/** Curls the apostrophes inside words ("don't"), whose result is always the same. False when the block
 *  has any other mark: nothing is changed then, and the block goes to remark-smartypants. */
function curlPlainBlock(block: Node): boolean {
  const literals = literalsOf(block, []);
  // Code counts as letters, as in remark-smartypants: a quote beside it is beside a word.
  const text = literals.map((n) => (n.type === "text" ? n.value : "A".repeat(n.value.length))).join("");
  if (text.includes('"') || OTHER_MARKS.test(text)) return false;
  if (!text.includes("'")) return true;
  for (let at = text.indexOf("'"); at >= 0; at = text.indexOf("'", at + 1)) {
    if (at === 0 || !LETTER_OR_DIGIT.test(text[at - 1]) || !LETTER_OR_DIGIT.test(text[at + 1] ?? "")) return false;
  }
  for (const node of literals) if (node.type === "text") node.value = node.value.replaceAll("'", "’");
  return true;
}

function collect(node: Node, rest: Node[]): void {
  if (!isParent(node)) return;
  if (BLOCKS.has(node.type)) {
    if (!curlPlainBlock(node)) rest.push(node);
    return;
  }
  for (const child of node.children) collect(child, rest);
}

/** Typographic quotes, dashes and ellipses: remark-smartypants' result, without its cost on plain text. */
export function remarkSmartQuotes() {
  const smartypants = (remarkSmartypants as unknown as () => (tree: Root) => void)();
  return (tree: Root) => {
    const rest: Node[] = [];
    collect(tree, rest);
    if (rest.length > 0) smartypants({ type: "root", children: rest } as Root);
  };
}
