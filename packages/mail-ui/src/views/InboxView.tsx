import { useMemo, type RefObject } from "react";
import { AttachmentPreviewModal } from "../components/AttachmentPreviewModal.js";
import { SkeletonRows } from "@rightkit/react-shell/react";
import { useInboxModel, type InboxSection } from "../models/useInboxModel.js";
import { InboxToolbar } from "./InboxToolbar.js";
import { InboxCategoryTabs } from "./InboxCategoryTabs.js";
import { InboxEmptyState } from "./InboxEmptyState.js";
import { InboxFolderBanner } from "./InboxFolderBanner.js";
import { InboxSearchChips } from "./InboxSearchChips.js";
import { InboxVirtualList } from "./InboxVirtualList.js";
import { SearchCoverageBanner } from "./SearchCoverageBanner.js";

const SECTION_NAMES: Record<InboxSection, string> = {
  unread: "Unread",
  starred: "Starred",
  rest: "Everything else",
};

export function InboxView({
  scrollRef,
}: {
  scrollRef: RefObject<HTMLDivElement | null>;
}) {
  const model = useInboxModel({ scrollRef });
  const namedItems = useMemo(
    () =>
      model.listItems.map((it) =>
        it.kind === "header" ? { kind: "header" as const, label: SECTION_NAMES[it.section] } : it,
      ),
    [model.listItems],
  );
  return (
    <>
      {model.listVisible && model.query.trim() && (
        <SearchCoverageBanner
          coverage={model.coverage}
          onDismiss={model.dismissCoverage}
        />
      )}
      {model.listVisible && (
        <InboxSearchChips
          hasOp={model.hasOp}
          query={model.query}
          searching={model.searching}
          toggleOp={model.toggleOp}
        />
      )}
      {model.listVisible && (
        <div className="thread-list flex flex-col">
          <InboxFolderBanner {...model.inputs.banner} />
          <InboxToolbar {...model.inputs.toolbar} />
          {model.categoryTabs && <InboxCategoryTabs {...model.inputs.categories} />}
          {model.state === "loading" ? (
            <SkeletonRows rows={9} />
          ) : model.state === "empty" ? (
            <InboxEmptyState {...model.inputs.empty} />
          ) : (
            <InboxVirtualList
              focusIdx={model.focusIdx}
              getTotalSize={model.virtual.totalSize}
              labelNameOf={model.labelNameOf}
              listItems={namedItems}
              measureElement={model.virtual.measureElement}
              onOpenAttachment={model.openAttachment}
              openingAttachmentKey={model.openingAttachmentKey}
              query={model.query}
              scrollMargin={model.virtual.scrollMargin}
              selected={model.selected}
              setListAnchor={model.virtual.setListAnchor}
              virtualItems={model.virtual.items}
            />
          )}
          {model.loadingMore && (
            <div className="list-foot flex justify-center px-2 pb-7 pt-4">
              <span className="list-foot-msg text-[13px] text-mr-muted">
                Loading older...
              </span>
            </div>
          )}
        </div>
      )}
      {model.preview && (
        <AttachmentPreviewModal
          preview={model.preview.attachment}
          onClose={model.preview.close}
          onDownload={model.preview.download}
        />
      )}
    </>
  );
}
