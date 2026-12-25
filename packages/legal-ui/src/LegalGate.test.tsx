import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LegalGate, type LegalGateProps, type LegalGateTheme } from "./LegalGate";

afterEach(() => {
  cleanup();
});

const theme: LegalGateTheme = {
  bg: "#F7F3EC",
  surface: "#FFFFFF",
  border: "#E4DCDA",
  text: "#272322",
  muted: "#686160",
  accent: "#FF5630",
  accentContrast: "#FFFFFF",
  fontDisplay: "Tanker, sans-serif",
  fontBody: "'Hanken Grotesk', sans-serif",
};

function baseProps(overrides: Partial<LegalGateProps> = {}): LegalGateProps {
  return {
    theme,
    appName: "HeardRight",
    trustLine: "HeardRight transcribes and listens for its wake word on your device.",
    documents: [
      { title: "License", url: "https://heardright.app/legal/license/" },
      { title: "End User License Agreement", url: "https://heardright.app/legal/eula/" },
    ],
    agreementStatement:
      "I have read and agree to the HeardRight License, End User License Agreement, Acceptable Use Policy, and Product Schedule.",
    variant: "first-run",
    onAgree: vi.fn(),
    onQuit: vi.fn(),
    ...overrides,
  };
}

describe("LegalGate", () => {
  it("names the heading from a drawn wordmark passed as heading", () => {
    render(<LegalGate {...baseProps({ heading: <svg role="img" aria-label="HeardRight" /> })} />);
    expect(screen.getByRole("heading", { level: 1, name: "HeardRight" }).textContent).toBe("");
  });

  it("draws the app name as text when no heading is passed", () => {
    render(<LegalGate {...baseProps()} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("HeardRight");
  });

  it("opens bundled documents through onOpen instead of a new window", async () => {
    const user = userEvent.setup();
    const onOpen = vi.fn();
    render(<LegalGate {...baseProps({ documents: [{ title: "License", onOpen }] })} />);
    const link = screen.getByRole("link", { name: "License" });
    expect(link).not.toHaveAttribute("target");
    await user.click(link);
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("keeps Agree disabled until a basis is chosen and the checkbox is ticked", async () => {
    const user = userEvent.setup();
    render(<LegalGate {...baseProps()} />);

    const agree = screen.getByRole("button", { name: /agree/i });
    expect(agree).toBeDisabled();

    await user.click(screen.getByRole("radio", { name: /for myself/i }));
    expect(agree).toBeDisabled();

    await user.click(screen.getByRole("checkbox"));
    expect(agree).toBeEnabled();
  });

  it("does not enable Agree from the checkbox alone", async () => {
    const user = userEvent.setup();
    render(<LegalGate {...baseProps()} />);

    await user.click(screen.getByRole("checkbox"));
    expect(screen.getByRole("button", { name: /agree/i })).toBeDisabled();
  });

  it("passes the selected eligibility basis to onAgree", async () => {
    const user = userEvent.setup();
    const onAgree = vi.fn();
    render(<LegalGate {...baseProps({ onAgree })} />);

    await user.click(screen.getByRole("radio", { name: /for an organization/i }));
    await user.click(screen.getByRole("checkbox"));
    await user.click(screen.getByRole("button", { name: /agree/i }));

    expect(onAgree).toHaveBeenCalledTimes(1);
    expect(onAgree).toHaveBeenCalledWith({ version: undefined, acceptedAt: expect.any(String), manifestSha256: undefined, eligibilityBasis: "enterprise" });
  });

  it("passes { version, acceptedAt, manifestSha256, eligibilityBasis } with a UTC ISO acceptedAt taken at click time", async () => {
    const user = userEvent.setup();
    const onAgree = vi.fn();
    const sha = "a".repeat(64);
    render(<LegalGate {...baseProps({ onAgree, version: "2026-10-01", manifestSha256: sha })} />);
    await user.click(screen.getByRole("radio", { name: /for myself/i }));
    await user.click(screen.getByRole("checkbox"));
    const before = Date.now();
    await user.click(screen.getByRole("button", { name: /agree/i }));
    const after = Date.now();
    expect(onAgree).toHaveBeenCalledTimes(1);
    const [arg, ...rest] = onAgree.mock.calls[0]!;
    expect(rest).toEqual([]);
    expect(Object.keys(arg).sort()).toEqual(["acceptedAt", "eligibilityBasis", "manifestSha256", "version"]);
    expect(arg).toMatchObject({ version: "2026-10-01", manifestSha256: sha, eligibilityBasis: "individual" });
    expect(arg.acceptedAt).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/);
    expect(new Date(arg.acceptedAt).toISOString()).toBe(arg.acceptedAt);
    expect(Date.parse(arg.acceptedAt)).toBeGreaterThanOrEqual(before);
    expect(Date.parse(arg.acceptedAt)).toBeLessThanOrEqual(after);
  });

  it("fires onQuit when Quit is clicked, independent of agreement state", async () => {
    const user = userEvent.setup();
    const onQuit = vi.fn();
    const onAgree = vi.fn();
    render(<LegalGate {...baseProps({ onQuit, onAgree })} />);

    await user.click(screen.getByRole("button", { name: /quit/i }));
    expect(onQuit).toHaveBeenCalledTimes(1);
    expect(onAgree).not.toHaveBeenCalled();
  });

  const ACCENT_RGB = "rgb(255, 86, 48)"; // theme.accent #FF5630, as jsdom normalizes it

  it("uses theme.accent as the Agree button's background", () => {
    render(<LegalGate {...baseProps()} />);
    const agree = screen.getByRole("button", { name: /agree/i });
    expect(agree.style.background).toBe(ACCENT_RGB);
  });

  it("registers a Tanker @font-face when wordmarkFontUrl is provided", () => {
    render(<LegalGate {...baseProps({ wordmarkFontUrl: "/fonts/Tanker-400.woff2" })} />);
    const style = document.head.querySelector('style[data-rightkit-legal-gate-font="/fonts/Tanker-400.woff2"]');
    expect(style).toBeTruthy();
    expect(style!.textContent).toContain('font-family: "Tanker"');
    expect(style!.textContent).toContain("/fonts/Tanker-400.woff2");
  });
  it("shows pending state", async () => {
    const { act, waitFor } = await import("@testing-library/react");
    const user = userEvent.setup();
    let resolveAccept!: () => void;
    const onAgree = vi.fn(() => new Promise<void>((resolve) => { resolveAccept = resolve; }));
    render(<LegalGate {...baseProps({ onAgree })} />);
    await user.click(screen.getByRole("radio", { name: /for myself/i }));
    await user.click(screen.getByRole("checkbox"));
    await user.click(screen.getByRole("button", { name: /agree/i }));
    const submitting = screen.getByRole("button", { name: "Saving…" });
    expect(submitting).toBeDisabled();
    expect(submitting).toHaveAttribute("aria-busy", "true");
    await act(async () => resolveAccept());
    await waitFor(() => expect(screen.getByRole("button", { name: /agree/i })).toBeEnabled());
  });

  it("shows rejection & permits retry", async () => {
    const user = userEvent.setup();
    const onAgree = vi.fn().mockRejectedValueOnce(new Error("network down"));
    render(<LegalGate {...baseProps({ onAgree })} />);
    await user.click(screen.getByRole("radio", { name: /for myself/i }));
    await user.click(screen.getByRole("checkbox"));
    const agree = screen.getByRole("button", { name: /agree/i });
    await user.click(agree);

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Couldn’t save your acceptance. Try again.");
    onAgree.mockResolvedValueOnce(undefined);
    await user.click(screen.getByRole("button", { name: /agree/i }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(onAgree).toHaveBeenCalledTimes(2);
  });

  it("contains synchronous throw", async () => {
    const user = userEvent.setup();
    const onAgree = vi.fn(() => {
      throw new Error("boom");
    });
    render(<LegalGate {...baseProps({ onAgree })} />);

    await user.click(screen.getByRole("radio", { name: /for myself/i }));
    await user.click(screen.getByRole("checkbox"));
    await user.click(screen.getByRole("button", { name: /agree/i }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Couldn’t save your acceptance. Try again.");
    expect(screen.getByRole("button", { name: /agree/i })).toBeEnabled();
  });
});

describe("LegalGate 0.2.2 props", () => {
  describe("agreeLabel", () => {
    it("replaces the idle label and keeps the pending label", async () => {
      const user = userEvent.setup();
      let resolveAccept!: () => void;
      const onAgree = vi.fn(() => new Promise<void>((resolve) => { resolveAccept = resolve; }));
      render(<LegalGate {...baseProps({ agreeLabel: "Accept and continue", onAgree })} />);
      expect(screen.queryByRole("button", { name: "Agree & continue" })).toBeNull();
      await user.click(screen.getByRole("radio", { name: /for myself/i }));
      await user.click(screen.getByRole("checkbox"));
      await user.click(screen.getByRole("button", { name: "Accept and continue" }));
      expect(screen.getByRole("button", { name: "Saving…" })).toBeDisabled();
      resolveAccept();
    });
  });

  describe("showQuit and quitLabel", () => {
    it("replaces the Quit label and still calls onQuit", async () => {
      const user = userEvent.setup();
      const onQuit = vi.fn();
      render(<LegalGate {...baseProps({ quitLabel: "Close MailRight", onQuit })} />);
      expect(screen.queryByRole("button", { name: "Quit" })).toBeNull();
      await user.click(screen.getByRole("button", { name: "Close MailRight" }));
      expect(onQuit).toHaveBeenCalledTimes(1);
    });
  });

  describe("renderError and onError", () => {
    async function failSave(props: Partial<LegalGateProps>, error: unknown) {
      const user = userEvent.setup();
      const onAgree = vi.fn().mockRejectedValue(error);
      render(<LegalGate {...baseProps({ onAgree, ...props })} />);
      await user.click(screen.getByRole("radio", { name: /for myself/i }));
      await user.click(screen.getByRole("checkbox"));
      await user.click(screen.getByRole("button", { name: /agree/i }));
      return screen.findByRole("alert");
    }

    it("shows the generic text by default", async () => {
      const alert = await failSave({}, new Error("disk full"));
      expect(alert).toHaveTextContent("Couldn’t save your acceptance. Try again.");
      expect(alert).not.toHaveTextContent("disk full");
    });

    it("passes the rejection value to renderError and shows its output in the alert", async () => {
      const renderError = vi.fn((error: unknown) => <span data-testid="why">{(error as Error).message}</span>);
      const error = new Error("disk full");
      const alert = await failSave({ renderError }, error);
      expect(renderError).toHaveBeenCalledWith(error);
      expect(alert).toContainElement(screen.getByTestId("why"));
      expect(alert).toHaveTextContent("disk full");
      expect(alert).not.toHaveTextContent("Couldn’t save your acceptance.");
    });

    it("calls onError with the rejection value and still shows the default text", async () => {
      const onError = vi.fn();
      const error = { code: 17 };
      const alert = await failSave({ onError }, error);
      expect(onError).toHaveBeenCalledTimes(1);
      expect(onError).toHaveBeenCalledWith(error);
      expect(alert).toHaveTextContent("Couldn’t save your acceptance. Try again.");
    });

    it("calls onError for a synchronous throw", async () => {
      const user = userEvent.setup();
      const onError = vi.fn();
      const boom = new Error("boom");
      const onAgree = vi.fn(() => { throw boom; });
      render(<LegalGate {...baseProps({ onAgree, onError, renderError: () => "Retry later." })} />);
      await user.click(screen.getByRole("radio", { name: /for myself/i }));
      await user.click(screen.getByRole("checkbox"));
      await user.click(screen.getByRole("button", { name: /agree/i }));
      expect(await screen.findByRole("alert")).toHaveTextContent("Retry later.");
      expect(onError).toHaveBeenCalledWith(boom);
    });

    it("does not call onError on success", async () => {
      const user = userEvent.setup();
      const onError = vi.fn();
      render(<LegalGate {...baseProps({ onError })} />);
      await user.click(screen.getByRole("radio", { name: /for myself/i }));
      await user.click(screen.getByRole("checkbox"));
      await user.click(screen.getByRole("button", { name: /agree/i }));
      expect(onError).not.toHaveBeenCalled();
    });
  });
});
