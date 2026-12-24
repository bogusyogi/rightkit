import type { Document } from '@eigenpal/docx-editor-core/types/document';
import type { Paragraph } from '@eigenpal/docx-editor-core/types/content';

/** The paragraph a comment begins in, by comment id. */
export type CommentPlaces = Map<number, string>;

type Body = Document['package']['document']['content'];
type Node = { type?: string; id?: number; [key: string]: unknown };

/** Visits every node of the body with the paragraph around it: tables, links and controls nest. */
function visit(nodes: unknown, see: (node: Node, paragraph?: Paragraph) => void, paragraph?: Paragraph) {
  if (!Array.isArray(nodes)) return;
  for (const node of nodes as Node[]) {
    const around = node.type === 'paragraph' ? (node as unknown as Paragraph) : paragraph;
    see(node, around);
    for (const key of ['content', 'children', 'rows', 'cells']) visit(node[key], see, around);
  }
}

/** Where the comments of a file begin that have no mark in the editor's text. */
export function readCommentPlaces(body: Body, markedIds: Set<number>): CommentPlaces {
  const places: CommentPlaces = new Map();
  visit(body, (node, paragraph) => {
    if (node.type !== 'commentRangeStart' || node.id === undefined || markedIds.has(node.id)) return;
    if (paragraph?.paraId) places.set(node.id, paragraph.paraId);
  });
  return places;
}

/**
 * Puts a comment without a mark back on the paragraph it began in. The editor's text has no trace of
 * it, so the exact words are not known any more; without this Word would not show the comment.
 */
export function restoreCommentPlaces(body: Body, places: CommentPlaces, listedIds: Set<number>) {
  if (places.size === 0) return;
  const missing = new Map([...places].filter(([id]) => listedIds.has(id)));
  const paragraphs = new Map<string, Paragraph>();
  visit(body, (node, paragraph) => {
    if (node.type === 'commentRangeStart' && node.id !== undefined) missing.delete(node.id);
    if (paragraph?.paraId && !paragraphs.has(paragraph.paraId)) {
      paragraphs.set(paragraph.paraId, paragraph);
    }
  });
  for (const [id, paraId] of missing) {
    const paragraph = paragraphs.get(paraId);
    if (!paragraph) continue;
    paragraph.content = [
      { type: 'commentRangeStart', id },
      ...paragraph.content,
      { type: 'commentRangeEnd', id },
    ];
  }
}
