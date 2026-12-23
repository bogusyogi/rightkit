import { useState } from "react";
import type { ReferenceObject } from "@rightkit/agent-ui-core/lib/types/references";

/** The rendered/source switch of a document preview, resolving the body on first use. */
export function useDocumentPreview(
  reference: ReferenceObject,
  resolve?: (ref: ReferenceObject) => Promise<string> | string | null,
) {
  const [mode, setMode] = useState<"rendered" | "source">("rendered");
  const [resolved, setResolved] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  function ensureResolved() {
    if (resolved !== null || !resolve) return;
    setLoading(true);
    setError(null);
    try {
      const result = resolve(reference);
      if (result instanceof Promise) {
        result
          .then((value) => {
            setResolved(value ?? "");
            setLoading(false);
          })
          .catch((err: unknown) => {
            setError(err instanceof Error ? err.message : "resolve failed");
            setLoading(false);
          });
        return;
      }
      setResolved(result ?? "");
      setLoading(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : "resolve failed");
      setLoading(false);
    }
  }

  function selectMode(next: "rendered" | "source") {
    setMode(next);
    if (next === "rendered" || next === "source") {
      ensureResolved();
    }
  }

  return { mode, resolved, error, loading, selectMode };
}

/** Remove HTML-like tags from a document before rendering it as Markdown. A plain strip, not a sanitizer. */
export function stripHtmlTags(markdown: string): string {
  return markdown.replace(/<\/?[a-zA-Z][^>]*>/g, "");
}
