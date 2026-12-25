import type { Document } from '@eigenpal/docx-editor-core/types/document';
import { Step, StepResult } from 'prosemirror-transform';

/** What an edit replaced outside the body text: parts of the package, and of its document. */
interface Patch {
  package: Partial<Document['package']>;
  document: Partial<Document['package']['document']>;
}

/** The parts of `to` that differ from `from`. */
function changed<T extends object>(from: T, to: T, leaveOut: (keyof T)[]): Partial<T> {
  const parts: Partial<T> = {};
  for (const key of new Set([...Object.keys(from), ...Object.keys(to)]) as Set<keyof T>) {
    if (!leaveOut.includes(key) && from[key] !== to[key]) parts[key] = to[key];
  }
  return parts;
}

// The text belongs to the ProseMirror document and the comments to their own list.
const patch = (from: Document, to: Document): Patch => ({
  package: changed(from.package, to.package, ['document']),
  document: changed(from.package.document, to.package.document, ['content', 'comments']),
});

/**
 * An edit outside the body text (header, footer, page setup, notes) as a step that leaves the text
 * alone. The body's own undo history then holds every edit in order: one undo takes back one edit.
 */
export class DocumentStep extends Step {
  constructor(
    readonly forward: Patch,
    readonly back: Patch
  ) {
    super();
  }

  static between(from: Document, to: Document) {
    return new DocumentStep(patch(from, to), patch(to, from));
  }

  applyTo(document: Document): Document {
    return {
      ...document,
      package: {
        ...document.package,
        ...this.forward.package,
        document: { ...document.package.document, ...this.forward.document },
      },
    };
  }

  apply(doc: Parameters<Step['apply']>[0]) {
    return StepResult.ok(doc);
  }

  invert() {
    return new DocumentStep(this.back, this.forward);
  }

  map() {
    return this;
  }

  toJSON(): never {
    throw new Error('A document edit cannot be written as JSON');
  }
}
