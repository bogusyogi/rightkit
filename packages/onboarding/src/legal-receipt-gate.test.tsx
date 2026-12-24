import { describe, expect, it } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { LegalReceiptGate } from "./legal-receipt-gate.js";

const contract = { version: "v3", documentsHash: "sha256:abc" } as Parameters<typeof LegalReceiptGate>[0]["contract"];
const receipt = { version: "v3", documentsHash: "sha256:abc", acceptedAt: "2026-10-20T08:30:00.000Z", eligibilityBasis: "enterprise" };

describe("LegalReceiptGate", () => {
  it("shows the required screen without the children until a current receipt is read", async () => {
    const port = { read: async () => null };
    render(
      <LegalReceiptGate port={port} contract={contract} required={() => <p>accept first</p>}>
        <p>the workspace</p>
      </LegalReceiptGate>,
    );
    await waitFor(() => expect(screen.getByText("accept first")).toBeTruthy());
    expect(screen.queryByText("the workspace")).toBeNull();
  });

  it("shows the children once the stored receipt is current", async () => {
    const port = { read: async () => receipt };
    render(
      <LegalReceiptGate port={port} contract={contract} required={() => <p>accept first</p>}>
        <p>the workspace</p>
      </LegalReceiptGate>,
    );
    await waitFor(() => expect(screen.getByText("the workspace")).toBeTruthy());
    expect(screen.queryByText("accept first")).toBeNull();
  });
});
