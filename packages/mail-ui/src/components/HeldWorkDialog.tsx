// The list of held work: send each item again or discard it. Drawn from a useHeldWork model.
import { Button, Dialog } from "@rightkit/react-shell/react";
import type { useHeldWork } from "../models/useHeldWork.js";
import { mailLabels } from "../lib/host.js";

export function HeldWorkDialog({ model }: { model: ReturnType<typeof useHeldWork> }) {
  if (!model.open) return null;
  const labels = mailLabels();
  return (
    <Dialog
      title={labels.heldTitle}
      description={labels.heldWarning}
      width={520}
      onClose={model.close}
      actions={
        <Button variant="ghost" onClick={model.close}>
          {labels.heldClose}
        </Button>
      }
    >
      <ul className="held-work-list max-h-[50vh] overflow-y-auto">
        {model.items.map((item) => (
          <li key={item.key} className="held-work-item border-b border-mr-line py-2">
            <div className="font-semibold">{item.subject}</div>
            {item.recipient !== null && (
              <div className="text-xs">
                {item.recipient ? labels.heldRecipient(item.recipient) : labels.heldNoRecipient}
              </div>
            )}
            {item.change !== null && <div className="text-xs">{item.change}</div>}
            <div className="text-xs text-mr-muted">{item.when}</div>
            <div className="text-xs text-mr-muted">{labels.heldAccount(item.account)}</div>
            {item.error && (
              <div role="alert" className="text-xs text-mr-danger">
                {item.error}
              </div>
            )}
            <div className="flex gap-2 pt-1">
              <Button variant="ghost" size="sm" disabled={item.busy} onClick={item.sendAgain}>
                {labels.heldSendAgain}
              </Button>
              <Button variant="ghost" size="sm" className="text-mr-danger" disabled={item.busy} onClick={item.discard}>
                {labels.heldDiscard}
              </Button>
            </div>
          </li>
        ))}
      </ul>
    </Dialog>
  );
}
