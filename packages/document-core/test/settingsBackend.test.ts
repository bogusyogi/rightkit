import type { SettingsBackend, SettingsSnapshot, SettingsValues } from "@rightkit/settings-ui";
import { describe, expect, it, vi } from "vitest";
import { createSettingsBackend, type SettingsBackendDeps } from "../src/settings/settingsBackend";

function native(overrides: Partial<SettingsBackend> = {}): SettingsBackend {
  return {
    load: vi.fn(async (): Promise<SettingsSnapshot> => ({ values: { a: 1 }, revision: 7 })),
    patch: vi.fn(
      async (patch: SettingsValues): Promise<SettingsSnapshot> => ({
        values: { a: 1, ...patch },
        revision: 8,
      }),
    ),
    ...overrides,
  };
}

function deps(overrides: Partial<SettingsBackendDeps> = {}): SettingsBackendDeps {
  return {
    native: native(),
    parse: (values) => ({ ...values, parsed: true }),
    readCache: () => null,
    writeCache: vi.fn(),
    keys: ["a", "b"],
    ...overrides,
  };
}

describe("settings backend", () => {
  it("adopts the stored document and its revision without writing", async () => {
    const d = deps();
    const snapshot = await createSettingsBackend(d).load();
    expect(d.native?.patch).not.toHaveBeenCalled();
    expect(snapshot.revision).toBe(7);
    expect(snapshot.values).toMatchObject({ a: 1, parsed: true });
  });

  it("seeds an empty document from the boot cache with a revision-checked patch", async () => {
    const d = deps({
      native: native({ load: vi.fn(async () => ({ values: {}, revision: 0 })) }),
      readCache: () => ({ a: 1, removedSetting: true }),
    });
    const snapshot = await createSettingsBackend(d).load();
    // Only keys the native schema accepts are seeded.
    expect(d.native?.patch).toHaveBeenCalledWith({ a: 1 }, 0);
    expect(snapshot.revision).toBe(8);
  });

  it("adopts the document another writer created while seeding", async () => {
    const conflict = Object.assign(new Error("stale"), { code: "revision_conflict" });
    const load = vi
      .fn<() => Promise<SettingsSnapshot>>()
      .mockResolvedValueOnce({ values: {}, revision: 0 })
      .mockResolvedValueOnce({ values: { a: 5 }, revision: 3 });
    const d = deps({
      native: native({
        load,
        patch: vi.fn(async () => {
          throw conflict;
        }),
      }),
      readCache: () => ({ a: 1 }),
    });
    const snapshot = await createSettingsBackend(d).load();
    expect(snapshot.revision).toBe(3);
    expect(snapshot.values).toMatchObject({ a: 5 });
  });

  it("lets the bridge's revision_conflict reach the settings store unchanged", async () => {
    const conflict = Object.assign(new Error("stale"), { code: "revision_conflict" });
    const d = deps({
      native: native({
        patch: vi.fn(async () => {
          throw conflict;
        }),
      }),
    });
    await expect(createSettingsBackend(d).patch({ b: 2 }, 7)).rejects.toMatchObject({
      code: "revision_conflict",
    });
    expect(d.native?.patch).toHaveBeenCalledWith({ b: 2 }, 7);
  });

  it("merges locally and keeps the boot cache when there is no native host", async () => {
    const d = deps({ native: null, readCache: () => ({ a: 1 }) });
    const backend = createSettingsBackend(d);
    const snapshot = await backend.patch({ b: 2, a: null }, 0);
    expect(snapshot.values).toMatchObject({ b: 2, parsed: true });
    expect(snapshot.values).not.toHaveProperty("a");
    expect(d.writeCache).toHaveBeenCalled();
  });
});
