import type { Comment } from "@eigenpal/docx-editor-core/types/content";
import { renderHook } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it } from "vitest";
import { revisionParentOf } from "../src/upstream/eigenpal-docx-editor-react/components/DocxEditor/commentFactories";
import { useCommentLifecycle } from "../src/upstream/eigenpal-docx-editor-react/components/DocxEditor/hooks/useCommentLifecycle";

// A file where insertion 1 and comment 1 share a number, and comment 3 lies inside the insertion.
const comment = (id: number): Comment => ({ id, author: "A", content: [] });
const overlaps = new Map([[3, 1]]);

describe("a comment inside a tracked change", () => {
  it("is linked to the change and does not become a reply to the comment of the same number", () => {
    const loaded = [comment(1), comment(3)];
    const { result } = renderHook(() => {
      const [comments, setComments] = useState(loaded);
      useCommentLifecycle({
        commentToRevision: overlaps,
        setComments,
        pmState: null,
        isLoading: true,
        trackedChangesCount: 0,
        setShowCommentsSidebar: () => {},
        trackedChangesLoadedRef: { current: false },
      });
      return comments;
    });

    const linked = result.current.find((c) => c.id === 3)!;
    expect(linked.parentId).toBeUndefined();
    expect(revisionParentOf(linked)).toBe(1);
  });
});
