import { useMemo, useState, type ComponentType, type KeyboardEvent, type ReactNode } from "react";
import type { MarkdownDocumentCore } from "../../core/MarkdownDocumentCore.js";
import { MarkdownRawBlockEditor } from "../raw/MarkdownRawBlockEditor.js";
import {
  comparisonForm,
  faqForm,
  stepperForm,
  tableForm,
  type BlockForm,
  type ComparisonForm,
  type FaqForm,
  type StepperForm,
  type TableForm,
} from "./semanticBlockForms.js";
import { useMarkdownBlockDraft } from "../useMarkdownBlockDraft.js";
import { MarkdownBlockDraftStatus } from "../MarkdownBlockDraftStatus.js";

interface SemanticEditorProps {
  core: MarkdownDocumentCore;
  range: { from: number; to: number };
  onClose?: () => void;
}

interface FormProps<T> extends SemanticEditorProps {
  form: BlockForm<T>;
}

/** The form for the block, or its source when the form could not write all of it back. */
function formOrSource<T>(
  read: (source: string) => BlockForm<T> | null,
  Form: ComponentType<FormProps<T>>,
) {
  return function SemanticBlockEditor({ core, range, onClose }: SemanticEditorProps): ReactNode {
    // Read when the editor opens: a later change of the document must not swap an editor in use.
    const form = useMemo(
      () => read(core.snapshot().logicalSource.slice(range.from, range.to)),
      [core, range.from, range.to],
    );
    return form ? (
      <Form core={core} range={range} onClose={onClose} form={form} />
    ) : (
      <MarkdownRawBlockEditor core={core} range={range} onClose={onClose} />
    );
  };
}

type SemanticDraft = ReturnType<typeof useMarkdownBlockDraft>;

function DraftActions({ draft, onClose }: { draft: SemanticDraft; onClose?: () => void }) {
  const done = async () => {
    const result = await draft.done();
    if (result.outcome === "done") onClose?.();
  };
  const discard = async () => {
    const result = await draft.discard();
    if (result.outcome === "discarded" || result.outcome === "missing") onClose?.();
  };
  return (
    <>
      <MarkdownBlockDraftStatus snapshot={draft.snapshot} />
      <div className="vr-protected-editor-actions">
        <button type="button" className="vr-protected-editor-button" onClick={() => void discard()}>
          Cancel
        </button>
        <button
          type="button"
          className="vr-protected-editor-button vr-protected-editor-button--primary"
          onClick={() => void done()}
        >
          Done
        </button>
      </div>
    </>
  );
}

function discardOnEscape(event: KeyboardEvent, draft: SemanticDraft, onClose?: () => void) {
  if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
    event.preventDefault();
    void draft.done().then((result) => {
      if (result.outcome === "done") onClose?.();
    });
    return;
  }
  if (event.key !== "Escape") return;
  event.preventDefault();
  void draft.discard().then((result) => {
    if (result.outcome === "discarded" || result.outcome === "missing") onClose?.();
  });
}

function FaqFields({ core, range, onClose, form }: FormProps<FaqForm>): ReactNode {
  const [items, setItems] = useState(form.value.items);
  const draft = useMarkdownBlockDraft(core, "faq", range);

  const commit = (next: FaqForm["items"]) => {
    setItems(next);
    draft.update(form.write({ items: next }));
  };

  return (
    <div
      data-testid="markdown-faq-editor"
      className="space-y-2"
      onKeyDown={(event) => discardOnEscape(event, draft, onClose)}
    >
      {items.map((item, i) => (
        <div key={i} className="rounded border border-line p-2">
          <input
            type="text"
            value={item.question}
            placeholder="Question"
            onChange={(e) =>
              commit(items.map((it, j) => (j === i ? { ...it, question: e.target.value } : it)))
            }
            className="vr-protected-editor-input mb-1 w-full"
          />
          <textarea
            value={item.answer}
            placeholder="Answer"
            onChange={(e) =>
              commit(items.map((it, j) => (j === i ? { ...it, answer: e.target.value } : it)))
            }
            rows={3}
            className="vr-protected-editor-textarea w-full"
          />
        </div>
      ))}
      <DraftActions draft={draft} onClose={onClose} />
    </div>
  );
}

function StepperFields({ core, range, onClose, form }: FormProps<StepperForm>): ReactNode {
  const [title, setTitle] = useState(form.value.title ?? "");
  const [steps, setSteps] = useState(form.value.steps);
  const draft = useMarkdownBlockDraft(core, "stepper", range);

  const commit = (nextTitle: string, nextSteps: string[]) => {
    setTitle(nextTitle);
    setSteps(nextSteps);
    draft.update(form.write({ title: nextTitle || null, steps: nextSteps }));
  };

  return (
    <div
      data-testid="markdown-stepper-editor"
      className="space-y-2"
      onKeyDown={(event) => discardOnEscape(event, draft, onClose)}
    >
      <input
        type="text"
        value={title}
        placeholder="Title"
        onChange={(e) => commit(e.target.value, steps)}
        className="vr-protected-editor-input w-full font-semibold"
      />
      {steps.map((step, i) => (
        <input
          key={i}
          type="text"
          value={step}
          placeholder={`Step ${i + 1}`}
          onChange={(e) =>
            commit(
              title,
              steps.map((s, j) => (j === i ? e.target.value : s)),
            )
          }
          className="vr-protected-editor-input w-full"
        />
      ))}
      <DraftActions draft={draft} onClose={onClose} />
    </div>
  );
}

function ComparisonFields({ core, range, onClose, form }: FormProps<ComparisonForm>): ReactNode {
  const [leftTitle, setLeftTitle] = useState(form.value.left.title);
  const [rightTitle, setRightTitle] = useState(form.value.right.title);
  const [leftItems, setLeftItems] = useState(form.value.left.items);
  const [rightItems, setRightItems] = useState(form.value.right.items);
  const draft = useMarkdownBlockDraft(core, "comparison", range);

  const commit = (next: {
    leftTitle: string;
    rightTitle: string;
    leftItems: string[];
    rightItems: string[];
  }) => {
    setLeftTitle(next.leftTitle);
    setRightTitle(next.rightTitle);
    setLeftItems(next.leftItems);
    setRightItems(next.rightItems);
    draft.update(
      form.write({
        left: { title: next.leftTitle, items: next.leftItems },
        right: { title: next.rightTitle, items: next.rightItems },
      }),
    );
  };

  return (
    <div
      data-testid="markdown-comparison-editor"
      className="grid grid-cols-2 gap-2"
      onKeyDown={(event) => discardOnEscape(event, draft, onClose)}
    >
      <div>
        <input
          type="text"
          value={leftTitle}
          onChange={(e) => commit({ leftTitle: e.target.value, rightTitle, leftItems, rightItems })}
          className="vr-protected-editor-input w-full font-semibold"
        />
        {leftItems.map((item, i) => (
          <input
            key={i}
            type="text"
            value={item}
            onChange={(e) =>
              commit({
                leftTitle,
                rightTitle,
                leftItems: leftItems.map((it, j) => (j === i ? e.target.value : it)),
                rightItems,
              })
            }
            className="vr-protected-editor-input w-full"
          />
        ))}
      </div>
      <DraftActions draft={draft} onClose={onClose} />
      <div>
        <input
          type="text"
          value={rightTitle}
          onChange={(e) => commit({ leftTitle, rightTitle: e.target.value, leftItems, rightItems })}
          className="vr-protected-editor-input w-full font-semibold"
        />
        {rightItems.map((item, i) => (
          <input
            key={i}
            type="text"
            value={item}
            onChange={(e) =>
              commit({
                leftTitle,
                rightTitle,
                leftItems,
                rightItems: rightItems.map((it, j) => (j === i ? e.target.value : it)),
              })
            }
            className="vr-protected-editor-input w-full"
          />
        ))}
      </div>
    </div>
  );
}

function TableFields({ core, range, onClose, form }: FormProps<TableForm>): ReactNode {
  const [headers, setHeaders] = useState(form.value.headers);
  const [rows, setRows] = useState(form.value.rows);
  const draft = useMarkdownBlockDraft(core, "richTable", range);

  const commit = (nextHeaders: string[], nextRows: string[][]) => {
    setHeaders(nextHeaders);
    setRows(nextRows);
    draft.update(form.write({ headers: nextHeaders, rows: nextRows }));
  };

  return (
    <div
      data-testid="markdown-rich-table-editor"
      onKeyDown={(event) => discardOnEscape(event, draft, onClose)}
    >
      <table className="w-full border-collapse">
        <thead>
          <tr>
            {headers.map((h, i) => (
              <th key={i}>
                <input
                  type="text"
                  value={h}
                  onChange={(e) =>
                    commit(
                      headers.map((h2, j) => (j === i ? e.target.value : h2)),
                      rows,
                    )
                  }
                  className="vr-protected-editor-input w-full"
                />
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, ri) => (
            <tr key={ri}>
              {row.map((cell, ci) => (
                <td key={ci}>
                  <input
                    type="text"
                    value={cell}
                    onChange={(e) =>
                      commit(
                        headers,
                        rows.map((r, rj) =>
                          rj === ri ? r.map((c, ck) => (ck === ci ? e.target.value : c)) : r,
                        ),
                      )
                    }
                    className="vr-protected-editor-input w-full"
                  />
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      <DraftActions draft={draft} onClose={onClose} />
    </div>
  );
}

export const MarkdownFaqEditor = formOrSource(faqForm, FaqFields);
export const MarkdownStepperEditor = formOrSource(stepperForm, StepperFields);
export const MarkdownComparisonEditor = formOrSource(comparisonForm, ComparisonFields);
export const MarkdownRichTableEditor = formOrSource(tableForm, TableFields);
