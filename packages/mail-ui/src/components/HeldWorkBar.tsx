// A bar that shows only while something is held, and opens the list of it.
import { Button } from "@rightkit/react-shell/react";
import { useHeldWork } from "../models/useHeldWork.js";
import { mailLabels } from "../lib/host.js";
import { HeldWorkDialog } from "./HeldWorkDialog.js";

export function HeldWorkBar() {
  const model = useHeldWork();
  if (model.items.length === 0) return null;
  const labels = mailLabels();
  return (
    <>
      <div className="folder-banner" role="status">
        <span>{labels.heldSummary(model.messages, model.changes)}</span>
        <Button variant="ghost" className="banner-link" onClick={model.review}>
          {labels.heldReview}
        </Button>
      </div>
      <HeldWorkDialog model={model} />
    </>
  );
}
