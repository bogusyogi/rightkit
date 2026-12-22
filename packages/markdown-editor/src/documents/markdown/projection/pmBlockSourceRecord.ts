import type { Node as ProseMirrorNode } from "prosemirror-model";

/** Authored source by block node object; see `pmBlockSource.ts`. */
const recorded = new WeakMap<ProseMirrorNode, string>();

export const recordedBlockSource = (node: ProseMirrorNode): string | undefined =>
  recorded.get(node);
export const recordBlockSource = (node: ProseMirrorNode, source: string): void => {
  recorded.set(node, source);
};

/**
 * The separator before a block. A block made inside the editor has none and gets a blank line. A
 * projected block with neither separator nor text stands for source its neighbour carries.
 */
export function pmBlockPrefix(node: ProseMirrorNode, index: number): string {
  const stored = String(node.attrs.prefix ?? "");
  if (index === 0 || stored !== "" || recorded.get(node) === "") return stored;
  return "\n\n";
}
