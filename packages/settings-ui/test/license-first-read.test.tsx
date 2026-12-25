// @vitest-environment jsdom
// What a licence section behind `firstRead` says before, during and after the first read, and the manual-download row.
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LICENSE_MESSAGES, LicenseClientError, licenseMessage, type LicenseView } from "@rightkit/license";
import { DEACTIVATED, LIFETIME_PRO, licenseView } from "../src/__fixtures__/license-view.js";
import { ManualDownloadRow, licenseSection, type LicenseGateState, type LicenseOptions } from "../src/index.js";

afterEach(() => cleanup());

const client = (status: () => Promise<LicenseView>) => ({
  status,
  activate: async () => LIFETIME_PRO,
  deactivate: async () => DEACTIVATED,
  onChange: async () => () => {},
});

const options = (source: LicenseOptions["client"]): LicenseOptions => ({
  client: source,
  purchaseUrl: "https://x.test",
  plan: ({ licensed, pro }) => (licensed && !pro ? <p>plan without pro</p> : undefined),
  labels: { activeDetail: (_kind, _until, pro) => (pro ? "active with pro" : "active without pro") },
  firstRead: {
    frame: ({ state, body }: { state: LicenseGateState; body: ReactNode }) => (
      <div data-testid="frame" data-state={state}>{body}</div>
    ),
  },
});

const show = (source: LicenseOptions["client"]) => render(<>{licenseSection(options(source)).render()}</>);
const state = () => screen.getByTestId("frame").getAttribute("data-state");

describe("licenseSection firstRead", () => {
  it("says nothing while the first read is in flight", () => {
    const view = show(client(() => new Promise<LicenseView>(() => {})));
    expect(state()).toBe("loading");
    expect(view.container.textContent).toBe("");
  });

  it("a failed start shows the typed error's text", async () => {
    show(client(async () => { throw new LicenseClientError("network", "networkUnavailable"); }));
    expect((await screen.findByRole("alert")).textContent).toBe(LICENSE_MESSAGES.networkUnavailable);
    expect(state()).toBe("failed");
  });

  it("a build with licensing switched off says so and offers no key or purchase", async () => {
    show(client(async () => licenseView({ mode: "disabled" })));
    await screen.findByText(licenseMessage("unconfigured"));
    expect(state()).toBe("disabled");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("a licensed plan below pro gets the plan panel and the non-pro wording", async () => {
    show(client(async () => licenseView({ ...LIFETIME_PRO, tier: "plus" })));
    await screen.findByText("plan without pro");
    await screen.findByText("active without pro");
    expect(state()).toBe("ready");
  });

  it("a pro licence gets no plan panel and the pro wording", async () => {
    show(client(async () => LIFETIME_PRO));
    await screen.findByText("active with pro");
    expect(screen.queryByText("plan without pro")).toBeNull();
  });

  it("a section read that fails after the first read never shows the free state", async () => {
    let reads = 0;
    const view = show(client(async () => {
      if (++reads > 1) throw new LicenseClientError("busy", "busy");
      return LIFETIME_PRO;
    }));
    await screen.findByText(LICENSE_MESSAGES.unknown);
    expect(view.container.textContent).not.toContain("No licence key is active on this device.");
    expect(view.container.textContent).not.toContain("Free");
    expect(screen.queryByRole("button", { name: "Get a licence" })).toBeNull();
  });
});

describe("ManualDownloadRow", () => {
  const adapter = (pending: boolean, open: () => Promise<void>) => ({
    check: async () => ({ kind: "idle" as const }),
    install: async () => ({ kind: "idle" as const }),
    manualDownload: { pending: () => pending, open },
  });

  it("is absent while nothing is staged", () => {
    const view = render(<ManualDownloadRow client={adapter(false, async () => {})} label="Manual" action="Get" />);
    expect(view.container.textContent).toBe("");
  });

  it("opens the staged download", async () => {
    const open = vi.fn(async () => {});
    render(<ManualDownloadRow client={adapter(true, open)} label="Manual" action="Get" />);
    await userEvent.setup().click(screen.getByRole("button", { name: "Get" }));
    expect(open).toHaveBeenCalledTimes(1);
  });
});
