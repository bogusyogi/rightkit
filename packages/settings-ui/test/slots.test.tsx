// @vitest-environment jsdom
// The slots and labels a host fills in: nav footer and heading, the updates adapter, the licence client and its wording and
// ids, the doctor section, and the about card. Assertions use plain vitest matchers.
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AutoUpdateClient, AutoUpdateStatus } from "@rightkit/app-update";
import { LICENSE_MESSAGES, LicenseClientError, type Lifecycle, type LicenseView } from "@rightkit/license";
import { DEACTIVATED, LIFETIME_PRO, licenseView } from "../src/__fixtures__/license-view.js";
import { SettingsPanel, UpdatesControls, aboutSection, createMemorySettings, doctorSection, licenseSection, standardSections, updatesSection, useUpdates } from "../src/index.js";
import type { DoctorCheck, LicenseClientLike, SettingsContext, SettingsSection, UpdatesAdapter } from "../src/index.js";

afterEach(() => cleanup());

const ctx: SettingsContext = { values: {}, set: async () => {}, patch: async () => {}, saving: false, error: null, clearError: () => {} };
const body = (s: SettingsSection): ReactNode => s.render(ctx);
const sections: SettingsSection[] = [
  { id: "a", label: "Alpha", render: () => <p>alpha body</p> },
  { id: "b", label: "Beta", render: () => <p>beta body</p> },
];
const panel = (props: Partial<Parameters<typeof SettingsPanel>[0]> = {}) => render(<SettingsPanel backend={createMemorySettings()} sections={sections} {...props} />);
const hasClass = (el: Element | null, name: string) => el?.classList.contains(name) === true;

describe("SettingsPanel nav slots", () => {
  it("renders navFooter at the bottom of the nav, after the items", async () => {
    panel({ navFooter: <span>Version 1.2.3</span> });
    const nav = await screen.findByRole("navigation");
    const footer = within(nav).getByText("Version 1.2.3");
    expect(hasClass(footer.parentElement, "rk-settings__navfooter")).toBe(true);
    expect(nav.lastElementChild).toBe(footer.parentElement);
  });
  it("omits navFooter when not given", async () => {
    panel();
    await screen.findByRole("navigation");
    expect(document.querySelector(".rk-settings__navfooter")).toBeNull();
  });
  it("heading: default Settings, custom node, and false omits it", async () => {
    panel();
    expect(await screen.findByRole("heading", { level: 2, name: "Settings" })).toBeTruthy();
    cleanup();
    panel({ navHeading: <em>Preferences</em> });
    expect(await screen.findByRole("heading", { level: 2, name: "Preferences" })).toBeTruthy();
    cleanup();
    panel({ title: "Old title", navHeading: false });
    await screen.findByRole("navigation");
    expect(document.querySelector(".rk-settings__title")).toBeNull();
    expect(screen.queryByText("Old title")).toBeNull();
    cleanup();
    panel({ title: "Old title" });
    expect(await screen.findByRole("heading", { level: 2, name: "Old title" })).toBeTruthy();
  });
  it("exposes aria-current and data-active on the active item only", async () => {
    const user = userEvent.setup();
    panel();
    const alpha = await screen.findByRole("button", { name: "Alpha" });
    const beta = screen.getByRole("button", { name: "Beta" });
    expect(alpha.getAttribute("aria-current")).toBe("page");
    expect(alpha.getAttribute("data-active")).toBe("true");
    expect(beta.hasAttribute("aria-current")).toBe(false);
    expect(beta.hasAttribute("data-active")).toBe(false);
    await user.click(beta);
    expect(beta.getAttribute("data-active")).toBe("true");
    expect(alpha.hasAttribute("data-active")).toBe(false);
    expect(screen.getByText("beta body")).toBeTruthy();
  });
  it("renderNavItem draws its own item content with the active state", async () => {
    const user = userEvent.setup();
    const renderNavItem = vi.fn((s: SettingsSection, st: { active: boolean }) => <span data-testid={`item-${s.id}`}>{st.active ? ">" : ""}{s.label}</span>);
    panel({ renderNavItem });
    await screen.findByTestId("item-a");
    expect(screen.getByTestId("item-a").textContent).toContain(">Alpha");
    expect(screen.getByTestId("item-b").textContent).toContain("Beta");
    expect(document.querySelector(".rk-settings__label")).toBeNull();
    // The button, its section id and click handling stay.
    await user.click(screen.getByTestId("item-b"));
    expect(screen.getByTestId("item-b").textContent).toContain(">Beta");
    expect(screen.getByTestId("item-b").closest("button")?.getAttribute("data-section-id")).toBe("b");
  });
  it("hideNav renders only the body for the controlled section", async () => {
    panel({ hideNav: true, activeId: "b" });
    expect(await screen.findByText("beta body")).toBeTruthy();
    expect(screen.queryByRole("navigation")).toBeNull();
    expect(hasClass(screen.getByTestId("settings-panel"), "rk-settings--no-nav")).toBe(true);
  });
});

describe("updates adapter", () => {
  const upd = (over: Partial<UpdatesAdapter> = {}): UpdatesAdapter & { check: ReturnType<typeof vi.fn>; install: ReturnType<typeof vi.fn> } =>
    ({ check: vi.fn(async (): Promise<AutoUpdateStatus> => ({ kind: "up_to_date" })), install: vi.fn(async (): Promise<AutoUpdateStatus> => ({ kind: "ready", version: "2.0.0", tier: "patch" })), ...over }) as never;

  it("drives the section with a function-style adapter", async () => {
    const user = userEvent.setup();
    const client = upd({ check: vi.fn(async (): Promise<AutoUpdateStatus> => ({ kind: "available", version: "2.0.0", tier: "patch", eligible: true })) });
    render(<>{body(updatesSection({ client, currentVersion: "1.0.0" }))}</>);
    await user.click(screen.getByRole("button", { name: "Check now" }));
    await user.click(await screen.findByRole("button", { name: "Install update" }));
    expect(client.check).toHaveBeenCalledTimes(1);
    expect(client.install).toHaveBeenCalledTimes(1);
    expect(await screen.findByText("Version 2.0.0 is ready to install.")).toBeTruthy();
  });
  it("still accepts an AutoUpdateClient", async () => {
    const user = userEvent.setup();
    const client: AutoUpdateClient = { checkOnce: vi.fn(async () => ({ kind: "up_to_date" }) as const), installAvailable: vi.fn(async () => ({ kind: "idle" }) as const) };
    render(<>{body(updatesSection({ client, currentVersion: "1.0.0" }))}</>);
    await user.click(screen.getByRole("button", { name: "Check now" }));
    expect(await screen.findByText("You are up to date.")).toBeTruthy();
    expect(client.checkOnce).toHaveBeenCalledTimes(1);
  });
  it("seeds the display from adapter.status (value or function) on mount", async () => {
    const seed: AutoUpdateStatus = { kind: "available", version: "3.0.0", tier: "update", eligible: true };
    render(<>{body(updatesSection({ client: upd({ status: seed }), currentVersion: "1.0.0" }))}</>);
    expect(await screen.findByText("Version 3.0.0 is available (update).")).toBeTruthy();
    cleanup();
    render(<>{body(updatesSection({ client: upd({ status: async () => ({ kind: "up_to_date" }) }), currentVersion: "1.0.0" }))}</>);
    expect(await screen.findByText("You are up to date.")).toBeTruthy();
  });
  it("routes every string through labels, including in-flight labels and the badge", async () => {
    const user = userEvent.setup();
    let release: (s: AutoUpdateStatus) => void = () => {};
    const client = upd({ check: vi.fn(() => new Promise<AutoUpdateStatus>((r) => { release = r; })) });
    const labels = { checkNow: "Check for Updates", checking: "Checking…", installUpdate: "Install and restart", installing: "Installing…", statusBadge: (s: AutoUpdateStatus) => `S:${s.kind}`, status: (s: AutoUpdateStatus) => `St:${s.kind}` };
    render(<>{body(updatesSection({ client, currentVersion: "1.0.0", labels }))}</>);
    const check = screen.getByRole("button", { name: "Check for Updates" });
    expect(screen.getByText("S:idle")).toBeTruthy();
    await user.click(check);
    const checking = await screen.findByRole("button", { name: "Checking…" });
    expect((checking as HTMLButtonElement).disabled).toBe(true);
    release({ kind: "available", version: "2.0.0", tier: "patch", eligible: true });
    const install = await screen.findByRole("button", { name: "Install and restart" });
    expect((install as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByText("St:available")).toBeTruthy();
    expect(screen.queryByText("Check now")).toBeNull();
  });
  it("labels the section nav entry and search entry", () => {
    const s = updatesSection({ client: upd(), currentVersion: "1", labels: { sectionLabel: "Software update", searchCheck: "Look for updates" } });
    expect(s.label).toBe("Software update");
    expect(s.entries?.[0]?.label).toBe("Look for updates");
    expect(updatesSection({ client: upd(), currentVersion: "1" }).label).toBe("Updates");
  });
  it("shows an adapter error as an error status", async () => {
    const user = userEvent.setup();
    render(<>{body(updatesSection({ client: upd({ check: async () => { throw new Error("offline"); } }), currentVersion: "1.0.0" }))}</>);
    await user.click(screen.getByRole("button", { name: "Check now" }));
    expect(await screen.findByText("offline")).toBeTruthy();
  });
  it("does not reset its status when the adapter is recreated on re-render", async () => {
    const user = userEvent.setup();
    const make = () => upd({ status: { kind: "idle" } });
    const view = (c: UpdatesAdapter) => <UpdatesControls client={c} />;
    const { rerender } = render(view(make()));
    await user.click(screen.getByRole("button", { name: "Check now" }));
    await screen.findByText("You are up to date.");
    rerender(view(make()));
    expect(screen.getByText("You are up to date.")).toBeTruthy();
  });
});

describe("UpdatesControls (embedded)", () => {
  it("works standalone inside another card, with no Settings row", async () => {
    const user = userEvent.setup();
    const client: UpdatesAdapter = { check: async () => ({ kind: "available", version: "2.0.0", tier: "update", eligible: true }), install: async () => ({ kind: "ready", version: "2.0.0", tier: "update" }) };
    const onRestart = vi.fn();
    render(<div className="my-card"><h3>About</h3><UpdatesControls client={client} onRestart={onRestart} labels={{ checkNow: "Check for Updates", installUpdate: "Install and restart" }} /></div>);
    expect(document.querySelector(".rk-sr")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Check for Updates" }));
    await user.click(await screen.findByRole("button", { name: "Install and restart" }));
    await user.click(await screen.findByRole("button", { name: "Restart now" }));
    expect(onRestart).toHaveBeenCalledTimes(1);
  });
  it("can hide the status and share a controller with surrounding UI", async () => {
    const user = userEvent.setup();
    const client: UpdatesAdapter = { check: async () => ({ kind: "up_to_date" }), install: async () => ({ kind: "idle" }) };
    function Host() {
      const c = useUpdates(client);
      return <><p data-testid="outside">{c.status.kind}</p><UpdatesControls controller={c} showStatus={false} /></>;
    }
    render(<Host />);
    expect(document.querySelector(".rk-updates__status")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Check now" }));
    await waitFor(() => expect(screen.getByTestId("outside").textContent).toContain("up_to_date"));
  });
  it("requires a client or controller", () => {
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    expect(() => render(<UpdatesControls />)).toThrow(/client or a controller/);
    spy.mockRestore();
  });
});

describe("license client adapter", () => {
  const active = LIFETIME_PRO;
  const make = (over: Partial<LicenseClientLike> = {}) => {
    const calls: string[] = [];
    const client: LicenseClientLike = {
      status: async () => active,
      activate: async (key) => { calls.push(`activate:${key}`); return active; },
      deactivate: async () => { calls.push("deactivate"); return DEACTIVATED; },
      ...over,
    };
    return { client, calls };
  };
  it("reads the current licence through status(); a client without status() shows the form", async () => {
    const a = make();
    render(<>{body(licenseSection({ client: a.client }))}</>);
    expect(await screen.findByRole("button", { name: "Deactivate" })).toBeTruthy();
    cleanup();
    const c = make({ status: undefined });
    render(<>{body(licenseSection({ client: c.client }))}</>);
    expect(await screen.findByLabelText("Licence key")).toBeTruthy();
  });
  it("activates through an app-private client and reports the licence", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const m = make({ status: async () => licenseView() });
    render(<>{body(licenseSection({ client: m.client, onChange }))}</>);
    await user.type(await screen.findByLabelText("Licence key"), "AAAA-BBBB");
    await user.click(screen.getByRole("button", { name: "Activate" }));
    await waitFor(() => expect(onChange).toHaveBeenCalledWith(active));
    expect(m.calls).toEqual(["activate:AAAA-BBBB"]);
  });
  it("awaits beforeDeactivate before deactivating", async () => {
    const user = userEvent.setup();
    const order: string[] = [];
    let unblock: () => void = () => {};
    const m = make({ deactivate: async () => { order.push("deactivate"); return DEACTIVATED; } });
    const beforeDeactivate = vi.fn(() => new Promise<void>((r) => { order.push("before"); unblock = () => { order.push("unblocked"); r(); }; }));
    render(<>{body(licenseSection({ client: m.client, beforeDeactivate }))}</>);
    await user.click(await screen.findByRole("button", { name: "Deactivate" }));
    await user.click(screen.getByRole("button", { name: "Confirm deactivate" }));
    await waitFor(() => expect(beforeDeactivate).toHaveBeenCalledTimes(1));
    expect(order).toEqual(["before"]);
    unblock();
    await waitFor(() => expect(order).toEqual(["before", "unblocked", "deactivate"]));
    expect(await screen.findByLabelText("Licence key")).toBeTruthy();
  });
  it("aborts the deactivation when beforeDeactivate throws and shows the error", async () => {
    const user = userEvent.setup();
    const deactivate = vi.fn(async () => DEACTIVATED);
    render(<>{body(licenseSection({ client: make({ deactivate }).client, beforeDeactivate: () => { throw new LicenseClientError("busy", "busy"); } }))}</>);
    await user.click(await screen.findByRole("button", { name: "Deactivate" }));
    await user.click(screen.getByRole("button", { name: "Confirm deactivate" }));
    expect(await screen.findByText(LICENSE_MESSAGES.busy)).toBeTruthy();
    expect(deactivate).not.toHaveBeenCalled();
  });
  it("accepts a sync beforeDeactivate", async () => {
    const user = userEvent.setup();
    const hook = vi.fn();
    const m = make();
    render(<>{body(licenseSection({ client: m.client, beforeDeactivate: hook }))}</>);
    await user.click(await screen.findByRole("button", { name: "Deactivate" }));
    await user.click(screen.getByRole("button", { name: "Confirm deactivate" }));
    await waitFor(() => expect(m.calls).toEqual(["deactivate"]));
    expect(hook).toHaveBeenCalledTimes(1);
  });
});

describe("about card replacement", () => {
  const about = { appName: "Acme", version: "1.0.0", links: [{ label: "Website", url: "https://x.test" }], copyright: "(c) Acme" };
  it("default render is unchanged", () => {
    render(<>{body(aboutSection(about))}</>);
    expect(screen.getByText("Acme")).toBeTruthy();
    expect(screen.getByText("Website")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy version info" })).toBeTruthy();
  });
  it("card fully replaces the default card but keeps panels", () => {
    render(<>{body(aboutSection({ ...about, card: <div data-testid="mine">logo + updates</div>, panels: <aside data-testid="panels" /> }))}</>);
    expect(screen.getByTestId("mine")).toBeTruthy();
    expect(screen.getByTestId("panels")).toBeTruthy();
    expect(screen.queryByText("Website")).toBeNull();
    expect(screen.queryByRole("button", { name: "Copy version info" })).toBeNull();
  });
  it("render replaces everything and receives the defaults", () => {
    const render_ = vi.fn(({ card, panels, info }: { card: ReactNode; panels: ReactNode; info: string }) => (
      <div data-testid="custom"><span data-testid="info">{info}</span>{card}{panels}</div>
    ));
    render(<>{body(aboutSection({ ...about, build: "42", panels: <i data-testid="p" />, render: render_ }))}</>);
    expect(screen.getByTestId("info").textContent).toContain("Acme 1.0.0 · build 42");
    expect(screen.getByText("Website")).toBeTruthy();
    expect(screen.getByTestId("p")).toBeTruthy();
    cleanup();
    render(<>{body(aboutSection({ ...about, render: () => <p data-testid="only">only me</p> }))}</>);
    expect(screen.getByTestId("only")).toBeTruthy();
    expect(screen.queryByText("Website")).toBeNull();
  });
  it("embeds UpdatesControls in an app-owned card through the standard config", () => {
    const client: UpdatesAdapter = { check: async () => ({ kind: "up_to_date" }), install: async () => ({ kind: "idle" }) };
    const [s] = standardSections({ about: { ...about, card: <div><b>Logo</b><UpdatesControls client={client} /></div> }, include: ["about"] });
    render(<>{body(s!)}</>);
    expect(screen.getByText("Logo")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Check now" })).toBeTruthy();
  });
});

describe("licence labels, ids and one-click deactivate", () => {
  const active = LIFETIME_PRO;
  const mk = (over: Partial<LicenseClientLike> = {}) => {
    const deactivate = vi.fn(async () => DEACTIVATED);
    return { deactivate, client: { status: async () => active, activate: async () => active, deactivate, ...over } as LicenseClientLike };
  };
  it("default output is unchanged (no ids, original strings, no wrapper)", async () => {
    const m = mk();
    const view = render(<>{body(licenseSection({ client: m.client }))}</>);
    expect(await screen.findByText("Deactivate this device")).toBeTruthy();
    expect(screen.getByText("Lifetime licence is active.")).toBeTruthy();
    expect(screen.getByText("Frees the seat so you can activate another device.")).toBeTruthy();
    expect(view.container.querySelector("[id]")).toBeNull();
    const s = licenseSection({ client: m.client });
    expect(s.label).toBe("Licence");
    expect(s.entries?.map((e) => e.label)).toEqual(["Licence status", "Activate licence key"]);
    cleanup();
    render(<>{body(licenseSection({ client: mk({ status: async () => licenseView() }).client }))}</>);
    expect((await screen.findByLabelText("Licence key")).getAttribute("placeholder")).toBe("XXXX-XXXX-XXXX-XXXX");
    expect(screen.getByText("Paste the key from your purchase email.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Activate" })).toBeTruthy();
    expect(screen.getByText("No licence key is active on this device.")).toBeTruthy();
    expect(screen.getByText("Free")).toBeTruthy();
  });
  it("rewords the active state (ScrapeRight: Pro active / Lifetime / Deactivate this device)", async () => {
    const s = licenseSection({ client: mk().client, labels: { activeStatusLabel: "Pro active", lifetime: "Lifetime", deactivateTitle: "Deactivate this device", deactivateHint: "Deactivate to move your license to another computer.", deactivate: "Deactivate this device", activeDetail: (k) => `${k} Pro is active on this device`, sectionLabel: "Pro", searchStatus: "Plan" } });
    render(<>{body(s)}</>);
    expect(await screen.findByText("Pro active")).toBeTruthy();
    expect(screen.getByText("Pro is active on this device", { exact: false })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Deactivate this device" })).toBeTruthy();
    expect(screen.getByText("Deactivate to move your license to another computer.")).toBeTruthy();
    expect(s.label).toBe("Pro");
    expect(s.entries?.[0]?.label).toBe("Plan");
  });
  it("rewords the activate state, the free state, the busy label and the rejection", async () => {
    const user = userEvent.setup();
    let release: (l: LicenseView) => void = () => {};
    const client = mk({ status: async () => licenseView(), activate: () => new Promise<LicenseView>((r) => { release = r; }) }).client;
    render(<>{body(licenseSection({ client, purchaseUrl: "https://x.test", labels: { keyTitle: "Already bought Pro?", keyHint: "The key is in your purchase email.", keyAria: "License key", keyPlaceholder: "SR-XXXX-XXXX-XXXX", activate: "Activate", activating: "Activating…", free: "Plan: Free", freeDetail: "Free plan.", notAccepted: "License key was not accepted.", purchaseTitle: "Upgrade?", purchase: "Get Pro" } }))}</>);
    expect(await screen.findByText("Already bought Pro?")).toBeTruthy();
    expect(screen.getByText("Free plan.")).toBeTruthy();
    expect(screen.getByText("Plan: Free")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Get Pro" })).toBeTruthy();
    expect(screen.getByText("Upgrade?")).toBeTruthy();
    const input = screen.getByLabelText("License key");
    expect(input.getAttribute("placeholder")).toBe("SR-XXXX-XXXX-XXXX");
    await user.type(input, "SR-1");
    await user.click(screen.getByRole("button", { name: "Activate" }));
    expect(((await screen.findByRole("button", { name: "Activating…" })) as HTMLButtonElement).disabled).toBe(true);
    release(licenseView({ status: "invalid", lifecycle: "invalid", message: "keyNotAccepted" }));
    expect(await screen.findByText("License key was not accepted.")).toBeTruthy();
  });
  it("rewords kinds, expired and rejected details", () => {
    const L = { trial: "Probe", subscription: "Term", expired: "Lapsed", expiredDetail: (k: string, u: string | null) => `${k} over ${u ? "on a date" : "now"}`, invalid: "Bad", rejectedDetail: "Nope." };
    render(<>{body(licenseSection({ client: mk({ status: async () => licenseView({ status: "invalid", lifecycle: "invalid" }) }).client, labels: L }))}</>);
    return screen.findByText("Bad").then(() => {
      expect(screen.getByText("Nope.")).toBeTruthy();
    });
  });
  it("applies stable ids", async () => {
    const view = render(<>{body(licenseSection({ client: mk({ status: async () => licenseView() }).client, planSlot: <p>plan</p>, ids: { section: "settings-pro", licenseKey: "settings-license-key", form: "f", activate: "a", status: "s" } }))}</>);
    const root = view.container.querySelector("#settings-pro")!;
    const plan = await screen.findByText("plan"); // above the rows, once the licence has been read
    expect(root.contains(plan)).toBe(true);
    expect(plan.compareDocumentPosition(root.querySelector("#s")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(root.querySelector("#settings-license-key")).toBe(await screen.findByLabelText("Licence key"));
    expect(view.container.querySelector('#settings-pro button[type="submit"]')).toBe(root.querySelector("#a"));
    expect(root.querySelector("form#f")).not.toBeNull();
    expect(root.querySelector("#s")?.getAttribute("role")).toBe("status");
    cleanup();
    const v2 = render(<>{body(licenseSection({ client: mk().client, ids: { deactivate: "d" } }))}</>);
    await screen.findByText("Deactivate this device");
    expect(v2.container.querySelector("button#d")).not.toBeNull();
  });
  it("two-step by default; confirmDeactivate:false deactivates on the first click", async () => {
    const user = userEvent.setup();
    const a = mk();
    render(<>{body(licenseSection({ client: a.client }))}</>);
    await user.click(await screen.findByRole("button", { name: "Deactivate" }));
    expect(a.deactivate).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Confirm deactivate" })).toBeTruthy();
    cleanup();
    const b = mk();
    const onChange = vi.fn();
    render(<>{body(licenseSection({ client: b.client, confirmDeactivate: false, onChange }))}</>);
    await user.click(await screen.findByRole("button", { name: "Deactivate" }));
    await waitFor(() => expect(b.deactivate).toHaveBeenCalledTimes(1));
    expect(screen.queryByRole("button", { name: "Confirm deactivate" })).toBeNull();
    await waitFor(() => expect(onChange).toHaveBeenCalledWith(DEACTIVATED));
    expect(await screen.findByLabelText("Licence key")).toBeTruthy();
  });
  it("one-click deactivate still honours beforeDeactivate failures", async () => {
    const user = userEvent.setup();
    const m = mk();
    render(<>{body(licenseSection({ client: m.client, confirmDeactivate: false, beforeDeactivate: () => { throw new LicenseClientError("busy", "busy"); } }))}</>);
    await user.click(await screen.findByRole("button", { name: "Deactivate" }));
    expect(await screen.findByText(LICENSE_MESSAGES.busy)).toBeTruthy();
    expect(m.deactivate).not.toHaveBeenCalled();
  });
});

describe("doctor section", () => {
  const mkChecks = (): { checks: DoctorCheck[]; runs: Record<string, ReturnType<typeof vi.fn>> } => {
    const runs = { a: vi.fn(async () => ({ ok: true, detail: "found" })), b: vi.fn(async () => ({ ok: false, detail: "missing", fix: "Install it" })), c: vi.fn(async () => { throw new Error("probe crashed"); }) };
    return { runs, checks: [{ id: "a", label: "Speech model", run: runs.a }, { id: "b", label: "ffmpeg", description: "Media tool", run: runs.b }, { id: "c", label: "OCR", run: runs.c }] };
  };
  it("renders idle: not-run badges, idle summary, descriptions, nothing run", () => {
    const { checks, runs } = mkChecks();
    render(<>{body(doctorSection({ checks }))}</>);
    expect(screen.getByText("Run the checks to see the engine status.")).toBeTruthy();
    expect(screen.getAllByText("not run")).toHaveLength(3);
    expect(screen.getByText("Media tool")).toBeTruthy();
    expect(runs.a).not.toHaveBeenCalled();
  });
  it("run all reports ok / failed / thrown, with detail, fix and summary", async () => {
    const user = userEvent.setup();
    const onResult = vi.fn();
    const { checks } = mkChecks();
    render(<>{body(doctorSection({ checks, onResult }))}</>);
    await user.click(screen.getByRole("button", { name: "Run all" }));
    expect(await screen.findByText("Last run: 1 of 3 passed.")).toBeTruthy();
    expect(screen.getByText("found")).toBeTruthy();
    expect(screen.getByText("missing")).toBeTruthy();
    expect(screen.getByText("Fix: Install it")).toBeTruthy();
    expect(screen.getByText("probe crashed")).toBeTruthy();
    expect(screen.getAllByText("needs attention")).toHaveLength(2);
    expect(screen.getByText("ok")).toBeTruthy();
    expect(onResult).toHaveBeenCalledTimes(3);
    expect(document.querySelector('[data-check-id="b"]')?.getAttribute("data-status")).toBe("fail");
  });
  it("shows a running state and disables run-all meanwhile", async () => {
    const user = userEvent.setup();
    let release: (r: { ok: boolean }) => void = () => {};
    render(<>{body(doctorSection({ checks: [{ id: "a", label: "A", run: () => new Promise((r) => { release = r; }) }] }))}</>);
    await user.click(screen.getByRole("button", { name: "Run all" }));
    expect(screen.getByText("Running diagnostics…")).toBeTruthy();
    expect((screen.getAllByRole("button", { name: "Checking…" })[0] as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("checking")).toBeTruthy();
    release({ ok: true });
    expect(await screen.findByText("Last run: 1 of 1 passed.")).toBeTruthy();
  });
  it("re-runs a single check only", async () => {
    const user = userEvent.setup();
    const { checks, runs } = mkChecks();
    render(<>{body(doctorSection({ checks }))}</>);
    await user.click(screen.getByRole("button", { name: "Re-run ffmpeg" }));
    await screen.findByText("missing");
    expect(runs.b).toHaveBeenCalledTimes(1);
    expect(runs.a).not.toHaveBeenCalled();
    expect(screen.getByText("Last run: 0 of 3 passed.")).toBeTruthy();
  });
  it("autoRun runs every check once on mount", async () => {
    const { checks, runs } = mkChecks();
    render(<>{body(doctorSection({ checks, autoRun: true }))}</>);
    await screen.findByText("Last run: 1 of 3 passed.");
    expect(runs.a).toHaveBeenCalledTimes(1);
    expect(runs.c).toHaveBeenCalledTimes(1);
  });
  it("labels and ids are overridable", async () => {
    const user = userEvent.setup();
    const { checks } = mkChecks();
    const s = doctorSection({
      checks,
      labels: { sectionLabel: "Diagnostics", groupTitle: "Diagnostics", summaryTitle: "System check", idle: "Model, media tools and sign-in readiness.", runAll: "Run Check", runAllBusy: "Checking…", summary: (p, t) => `Last run: ${p} of ${t} passed!`, ok: "OK", fail: "not found", notRun: "-", detailsLabel: "Show details", fixPrefix: "Try: ", rerun: "Again", rerunAria: "Again:", searchLabel: "Run check" },
      ids: { section: "doctor", summary: "sum", runAll: "run", list: "lst", check: (id) => `chk-${id}`, rerun: (id) => `re-${id}` },
    });
    const view = render(<>{body(s)}</>);
    expect(s.label).toBe("Diagnostics");
    expect(s.entries?.[0]?.label).toBe("Run check");
    expect(screen.getByText("Model, media tools and sign-in readiness.")).toBeTruthy();
    expect(screen.getByText("Show details")).toBeTruthy();
    expect(view.container.querySelector("#doctor #sum")).not.toBeNull();
    expect(view.container.querySelector("#lst #chk-a")).not.toBeNull();
    await user.click(view.container.querySelector("#run")!);
    expect(await screen.findByText("Last run: 1 of 3 passed!")).toBeTruthy();
    expect(screen.getByText("OK")).toBeTruthy();
    expect(screen.getAllByText("not found")).toHaveLength(2);
    expect(screen.getByText("Try: Install it")).toBeTruthy();
    expect(view.container.querySelector("#re-b")?.getAttribute("aria-label")).toBe("Again: ffmpeg");
    expect(screen.getAllByText("Again")).toHaveLength(3);
  });
  it("is opt-in in standardSections and absent by default", () => {
    const { checks } = mkChecks();
    expect(standardSections({}).some((s) => s.id === "doctor")).toBe(false);
    expect(standardSections({ doctor: { checks } }).map((s) => s.id)).toContain("doctor");
    expect(standardSections({ doctor: { checks }, omit: ["doctor"] }).some((s) => s.id === "doctor")).toBe(false);
  });
  it("ignores a stale run that finishes after a newer one", async () => {
    const user = userEvent.setup();
    const resolvers: Array<(r: { ok: boolean; detail: string }) => void> = [];
    render(<>{body(doctorSection({ checks: [{ id: "a", label: "A", run: () => new Promise((r) => resolvers.push(r)) }], labels: { rerunBusy: "Re-run" } }))}</>);
    await user.click(screen.getByRole("button", { name: "Run all" }));
    resolvers[0]!({ ok: true, detail: "first" });
    await screen.findByText("first");
    await user.click(screen.getByRole("button", { name: "Re-run A" }));
    resolvers[1]!({ ok: false, detail: "second" });
    expect(await screen.findByText("second")).toBeTruthy();
    expect(screen.queryByText("first")).toBeNull();
  });
});

describe("license verify purchase", () => {
  const ALL_LIFECYCLES: Lifecycle[] = ["unlicensed", "migration_required", "trial", "expired_trial", "active", "grace", "expired", "lifetime_provisional", "verification_required", "lifetime", "clock_repair_required", "revoked", "invalid"];
  const VERIFY: Lifecycle[] = ["verification_required", "migration_required", "lifetime_provisional", "clock_repair_required"];
  const at = (lifecycle: Lifecycle) => licenseView({ status: "active", lifecycle, tier: "pro", kind: "lifetime", revisionState: "active" });
  const refreshed = (view: LicenseView) => ({ view, outcome: "refreshed" as const });
  // Lets the first status() read settle, so the section has its lifecycle before the test looks for the button.
  const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 0)); });

  it.each(ALL_LIFECYCLES)("shows the button only for verification lifecycles (%s)", async (lifecycle) => {
    const client: LicenseClientLike = { status: async () => at(lifecycle), activate: async () => LIFETIME_PRO, deactivate: async () => DEACTIVATED, refresh: async () => refreshed(at(lifecycle)) };
    render(<>{body(licenseSection({ client }))}</>);
    await settle();
    const button = screen.queryByRole("button", { name: "Verify purchase" });
    if (VERIFY.includes(lifecycle)) expect(button).not.toBeNull();
    else expect(button).toBeNull();
  });

  it("is hidden when the client has no refresh", async () => {
    const client: LicenseClientLike = { status: async () => at("verification_required"), activate: async () => LIFETIME_PRO, deactivate: async () => DEACTIVATED };
    render(<>{body(licenseSection({ client }))}</>);
    await settle();
    expect(screen.queryByRole("button", { name: "Verify purchase" })).toBeNull();
  });

  it("calls refresh and applies the returned view like activate: onChange and the status row update", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const refresh = vi.fn(async () => refreshed(LIFETIME_PRO));
    const client: LicenseClientLike = { status: async () => at("verification_required"), activate: async () => LIFETIME_PRO, deactivate: async () => DEACTIVATED, refresh };
    render(<>{body(licenseSection({ client, onChange }))}</>);
    await user.click(await screen.findByRole("button", { name: "Verify purchase" }));
    await waitFor(() => expect(onChange).toHaveBeenCalledWith(LIFETIME_PRO));
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(await screen.findByText("Lifetime licence is active.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Verify purchase" })).toBeNull();
  });

  it("disables the button while refresh runs, then shows the fixed busy text on a typed error", async () => {
    const user = userEvent.setup();
    let fail!: (e: unknown) => void;
    const client: LicenseClientLike = { status: async () => at("verification_required"), activate: async () => LIFETIME_PRO, deactivate: async () => DEACTIVATED, refresh: () => new Promise((_, reject) => { fail = reject; }) };
    render(<>{body(licenseSection({ client }))}</>);
    await user.click(await screen.findByRole("button", { name: "Verify purchase" }));
    await waitFor(() => expect((screen.getByRole("button", { name: "Verify purchase" }) as HTMLButtonElement).disabled).toBe(true));
    fail(new LicenseClientError("busy", "busy"));
    expect(await screen.findByText(LICENSE_MESSAGES.busy)).toBeTruthy();
    expect((screen.getByRole("button", { name: "Verify purchase" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("shows only the generic text for an untyped refresh error, never its message", async () => {
    const user = userEvent.setup();
    const client: LicenseClientLike = { status: async () => at("migration_required"), activate: async () => LIFETIME_PRO, deactivate: async () => DEACTIVATED, refresh: async () => { throw new Error("server said: secret-detail"); } };
    render(<>{body(licenseSection({ client }))}</>);
    await user.click(await screen.findByRole("button", { name: "Verify purchase" }));
    expect(await screen.findByText(LICENSE_MESSAGES.unknown)).toBeTruthy();
    expect(document.body.textContent).not.toContain("secret-detail");
  });

  it("takes the labels.verify text and the verify id", async () => {
    const client: LicenseClientLike = { status: async () => at("lifetime_provisional"), activate: async () => LIFETIME_PRO, deactivate: async () => DEACTIVATED, refresh: async () => refreshed(at("lifetime_provisional")) };
    render(<>{body(licenseSection({ client, labels: { verify: "Check purchase" }, ids: { verify: "verify-btn" } }))}</>);
    await settle();
    expect(screen.getByRole("button", { name: "Check purchase" }).getAttribute("id")).toBe("verify-btn");
  });
});

describe("license provisional and staleness lines", () => {
  const DUE = Date.UTC(2027, 0, 15, 12);
  const STALE = Date.UTC(2026, 9, 1, 12);
  const fmt = (ms: number) => new Date(ms).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
  const view = (over: Partial<LicenseView>) => licenseView({ status: "active", lifecycle: "lifetime_provisional", tier: "pro", kind: "lifetime", stage: "provisional", revisionState: "active", ...over });
  const clientFor = (v: LicenseView): LicenseClientLike => ({ status: async () => v, activate: async () => LIFETIME_PRO, deactivate: async () => DEACTIVATED });

  it("shows 'Confirm by <date>' when confirmationDueAt is set", async () => {
    render(<>{body(licenseSection({ client: clientFor(view({ confirmationDueAt: DUE })) }))}</>);
    expect(await screen.findByText(`Confirm by ${fmt(DUE)}`)).toBeTruthy();
    expect(screen.queryByText(/Could not verify online since/)).toBeNull();
  });

  it("shows 'Could not verify online since <date>' when staleSince is set", async () => {
    render(<>{body(licenseSection({ client: clientFor(view({ staleSince: STALE })) }))}</>);
    expect(await screen.findByText(`Could not verify online since ${fmt(STALE)}`)).toBeTruthy();
    expect(screen.queryByText(/Confirm by/)).toBeNull();
  });

  it("shows both lines when both fields are set", async () => {
    render(<>{body(licenseSection({ client: clientFor(view({ confirmationDueAt: DUE, staleSince: STALE })) }))}</>);
    expect(await screen.findByText(`Confirm by ${fmt(DUE)}`)).toBeTruthy();
    expect(screen.getByText(`Could not verify online since ${fmt(STALE)}`)).toBeTruthy();
  });

  it("shows neither line when both fields are null", async () => {
    render(<>{body(licenseSection({ client: clientFor(view({})) }))}</>);
    await screen.findByText("Lifetime licence is active.");
    expect(screen.queryByText(/Confirm by/)).toBeNull();
    expect(screen.queryByText(/Could not verify online since/)).toBeNull();
  });

  it("rewords the prefixes with labels.confirmBy and labels.unverifiedSince", async () => {
    render(<>{body(licenseSection({ client: clientFor(view({ confirmationDueAt: DUE, staleSince: STALE })), labels: { confirmBy: "Confirm before", unverifiedSince: "Offline since" } }))}</>);
    expect(await screen.findByText(`Confirm before ${fmt(DUE)}`)).toBeTruthy();
    expect(screen.getByText(`Offline since ${fmt(STALE)}`)).toBeTruthy();
  });
});
