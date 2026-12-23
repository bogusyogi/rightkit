// @vitest-environment jsdom
// Default panel behaviour that the search and navigation tests do not cover: the nav-less panel keeps no search box, the
// find and Escape keys do nothing by default, and a search hit opens its section.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { SettingsPanel } from "../src/SettingsPanel.js";
import { SettingRow, SettingsGroup } from "../src/primitives.js";
import { createMemorySettings } from "../src/backends.js";
import type { SettingsSection } from "../src/types.js";

afterEach(() => cleanup());
// jsdom lacks CSS.escape and scrollIntoView, which revealSetting uses.
(globalThis as { CSS?: unknown }).CSS ??= { escape: (v: string) => v };
Element.prototype.scrollIntoView ??= () => {};

const sections: SettingsSection[] = [
  {
    id: "general", label: "General", group: "App", order: 100,
    entries: [{ id: "launch", label: "Launch at login" }, { id: "dock", label: "Show in dock" }],
    render: () => (
      <SettingsGroup title="Startup">
        <SettingRow id="launch" label="Launch at login" description="Start with the computer."><input type="checkbox" aria-label="Launch" /></SettingRow>
        <SettingRow id="dock" label="Show in dock" stacked><input aria-label="Dock" /></SettingRow>
      </SettingsGroup>
    ),
  },
  { id: "privacy", label: "Privacy", group: "App", order: 200, entries: [{ id: "telemetry", label: "Share telemetry" }], render: () => <SettingsGroup title="Data"><SettingRow id="telemetry" label="Share telemetry">t</SettingRow></SettingsGroup> },
];

const panel = (props: Partial<React.ComponentProps<typeof SettingsPanel>> = {}) =>
  render(<SettingsPanel backend={createMemorySettings({ a: 1 })} sections={sections} {...props} />);
const loaded = async () => {
  await screen.findByText("Launch at login");
};
const type = (value: string) => fireEvent.change(screen.getByLabelText("Search settings"), { target: { value } });

describe("0.3.4 default output", () => {
  it("hideNav with search left at its default stays without a search box", async () => {
    panel({ hideNav: true });
    await loaded();
    expect(screen.queryByLabelText("Search settings")).toBeNull();
  });

  it("Escape, Cmd+F and Ctrl+F do nothing by default", async () => {
    const v = panel();
    await loaded();
    type("dock");
    const before = v.container.innerHTML;
    fireEvent.keyDown(document.body, { key: "Escape" });
    fireEvent.keyDown(screen.getByLabelText("Search settings"), { key: "Escape" });
    fireEvent.keyDown(document.body, { key: "f", metaKey: true });
    fireEvent.keyDown(document.body, { key: "f", ctrlKey: true });
    expect((screen.getByLabelText("Search settings") as HTMLInputElement).value).toBe("dock");
    expect(document.activeElement).toBe(document.body);
    expect(v.container.innerHTML).toBe(before);
  });

  it("clicking a hit selects its section", async () => {
    const v = panel();
    await loaded();
    type("telemetry");
    fireEvent.click(screen.getByText("Share telemetry", { selector: "button.rk-settings__hit" }));
    expect(v.container.querySelector("article")?.getAttribute("aria-labelledby")).toBe("rk-sec-privacy");
  });
});
