// @vitest-environment jsdom
// The built-in licence and doctor sections: the text a user is shown for each state and failure. Their markup is not
// pinned here; the headless hooks behind them are tested in hooks.test.tsx.
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { LICENSE_MESSAGES, LicenseClientError, type LicenseView } from "@rightkit/license";
import { DEACTIVATED, LIFETIME_PRO, licenseView } from "../src/__fixtures__/license-view.js";
import { doctorSection, licenseSection } from "../src/index.js";
import type { DoctorCheck, SettingsContext, SettingsSection } from "../src/index.js";

afterEach(() => cleanup());

const ctx: SettingsContext = { values: {}, set: async () => {}, patch: async () => {}, saving: false, error: null, clearError: () => {} };
const body = (s: SettingsSection): ReactNode => s.render(ctx);
const client = (view: LicenseView = licenseView()) => ({ status: async () => view, activate: async () => LIFETIME_PRO, deactivate: async () => DEACTIVATED });

describe("licenseSection output", () => {
  it("free: says no key is active", async () => {
    render(<>{body(licenseSection({ client: client(), purchaseUrl: "https://x.test" }))}</>);
    await screen.findByText("No licence key is active on this device.");
  });

  it("invalid licence: shows the fixed text for its message code", async () => {
    render(<>{body(licenseSection({ client: client(licenseView({ status: "invalid", lifecycle: "invalid", message: "keyNotAccepted" })) }))}</>);
    await screen.findByText(LICENSE_MESSAGES.keyNotAccepted);
  });

  it("active with a pro tier shows the mapped tier badge", async () => {
    const v = render(<>{body(licenseSection({ client: client(LIFETIME_PRO), tierLabels: { pro: "Pro Plan" } }))}</>);
    await screen.findByRole("button", { name: "Deactivate" });
    expect(v.container.textContent).toContain("Pro Plan");
  });

  it("activation error: shows the fixed text of the typed error", async () => {
    const c = { ...client(), activate: async () => { throw new LicenseClientError("network", "networkUnavailable"); } };
    render(<>{body(licenseSection({ client: c }))}</>);
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Licence key"), "K");
    await user.click(screen.getByRole("button", { name: "Activate" }));
    await screen.findByText(LICENSE_MESSAGES.networkUnavailable);
  });
});

describe("doctorSection output", () => {
  const checks: DoctorCheck[] = [
    { id: "a", label: "A", description: "first", run: async () => ({ ok: true, detail: "fine" }) },
    { id: "b", label: "B", run: async () => ({ ok: false, detail: "broken", fix: "reinstall" }) },
    { id: "c", label: "C", run: () => { throw new Error("boom"); } },
  ];

  it("after run all, the summary counts the passed checks", async () => {
    render(<>{body(doctorSection({ checks, labels: { detailsLabel: "Details", groupTitle: "Engine" }, ids: { section: "sec", summary: "sum", runAll: "all", list: "lst", check: (i) => `c-${i}`, rerun: (i) => `r-${i}` } }))}</>);
    await userEvent.setup().click(screen.getByRole("button", { name: "Run all" }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("Last run: 1 of 3 passed."));
  });

  it("running: the summary says diagnostics are running", async () => {
    render(<>{body(doctorSection({ checks: [{ id: "a", label: "A", run: () => new Promise(() => {}) }] }))}</>);
    await userEvent.setup().click(screen.getByRole("button", { name: "Run all" }));
    await screen.findByText("Running diagnostics…");
  });
});
