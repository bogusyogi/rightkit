// @vitest-environment jsdom
// PK10-3: `LicenseBackend` over a native `LicenseView`, and the sign-in step wired to the app's rightkit-oauth commands.
import "@testing-library/jest-dom/vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Onboarding } from "./Onboarding.js";
import { licenseBackendFromView, signInBackendFromOAuth, type LicenseViewClient, type LicenseViewLike } from "./adapters.js";
import { licenseStep } from "./steps.js";
import type { OnboardingStepContext, SettingsBackend } from "./types.js";

afterEach(() => cleanup());

const messages: Record<string, string> = { none: "", trialRequested: "Check your email to start the trial.", trialRefused: "A trial could not be started for this email.", keyNotAccepted: "That licence key was not accepted.", networkUnavailable: "Could not reach the licence server." };
const messageText = (code: string) => messages[code] ?? "";
const view = (extra: Partial<LicenseViewLike> = {}): LicenseViewLike => ({ status: "none", lifecycle: "unlicensed", tier: null, validUntil: null, message: "none", ...extra });

describe("licenseBackendFromView", () => {
  function client(over: Partial<LicenseViewClient> = {}) {
    const status = vi.fn(async () => view());
    const activate = vi.fn(async (_key: string) => view({ status: "active", lifecycle: "active", tier: "plus" }));
    const requestTrial = vi.fn(async (_email: string) => ({ accepted: true, message: "trialRequested" }));
    return { status, activate, requestTrial, client: { status, activate, requestTrial, ...over } as LicenseViewClient };
  }

  it("passes the plans link through and renders in the licence step", async () => {
    const user = userEvent.setup();
    const openExternal = vi.fn();
    const c = client({ status: vi.fn(async () => view({ status: "active", lifecycle: "trial", tier: "pro", message: "trialRequested" })) });
    const backend = licenseBackendFromView(c.client, { messageText, purchaseUrl: "https://example.test/plans", openExternal, trialEmail: () => "a@example.com" });
    render(<>{licenseStep(backend).render({} as OnboardingStepContext)}</>);
    expect(await screen.findByText("Trial")).toBeInTheDocument();
    expect(screen.getByText("Check your email to start the trial.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "View plans" }));
    expect(openExternal).toHaveBeenCalledWith("https://example.test/plans");
    await user.click(screen.getByRole("button", { name: "Start trial" }));
    await waitFor(() => expect(c.requestTrial).toHaveBeenCalledWith("a@example.com"));
  });
});

describe("Onboarding signIn prop", () => {
  const legal = { appName: "AcmeRight", trustLine: "Trust.", documents: [{ title: "Terms", url: "https://example.test/terms" }], agreementStatement: "I agree.", theme: { bg: "#fff", surface: "#fff", border: "#ddd", text: "#000", muted: "#666", accent: "#70c", accentContrast: "#fff", fontDisplay: "system-ui", fontBody: "system-ui" } };
  const record = { version: "1", documentsHash: "h", acceptedAt: "2026-01-01T00:00:00.000Z", eligibilityBasis: "individual" };
  const settings = (step: number): SettingsBackend => {
    const values: Record<string, unknown> = { "onboarding.state": { version: 1, currentStep: step, completed: ["legal"], skipped: false, legalAccepted: true, legalAcceptance: record } };
    return { load: async () => ({ values: { ...values }, revision: 1 }), patch: async (patch) => { Object.assign(values, patch); return { values: { ...values }, revision: 2 }; } };
  };

  it("adds the sign-in step after the licence step, signs in, and exposes the backend as ctx.signIn to every step", async () => {
    const user = userEvent.setup();
    const signIn = signInBackendFromOAuth({ status: async () => ({ signedIn: false }), signIn: vi.fn(async () => ({ signedIn: true, account: "a@example.com" })) }, [{ id: "google" }]);
    const seen: Array<unknown> = [];
    const license = licenseBackendFromView({ status: async () => view(), activate: async () => view() });
    render(<Onboarding settings={settings(2)} legal={legal} license={license} signIn={signIn} steps={[{ id: "after", label: "After", title: "After", render: (ctx) => { seen.push(ctx.signIn); return <p>After body</p>; } }]} onComplete={vi.fn()} />);
    // Agreement, Licence, Sign in, After: the saved step 2 is the sign-in step.
    expect(await screen.findByRole("heading", { name: "Sign in" })).toBeInTheDocument();
    expect(screen.getByText(/Opens your browser/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Sign in with Google" }));
    expect(await screen.findByText("a@example.com")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Continue" }));
    expect(await screen.findByText("After body")).toBeInTheDocument();
    expect(seen.at(-1)).toBe(signIn);
  });

  it("shows no sign-in step without the prop, and ctx.signIn is undefined", async () => {
    const seen: Array<unknown> = [];
    render(<Onboarding settings={settings(1)} legal={legal} steps={[{ id: "a", label: "A", title: "A", render: (ctx) => { seen.push(ctx.signIn); return <p>A body</p>; } }]} onComplete={vi.fn()} />);
    expect(await screen.findByText("A body")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Sign in/ })).toBeNull();
    expect(seen.at(-1)).toBeUndefined();
  });
});
