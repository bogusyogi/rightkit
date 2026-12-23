import { create } from "zustand";

import { useSidePanelStore } from "./sidePanelStore.js";
import { writeStored } from "../lib/failures.js";

const STORAGE_KEY = "cr.layout.v1";

export type RightPanelTab =
  | "background-tasks"
  | "files"
  | "artifacts"
  | "review"
  | "execution"
  | "bots"
  | "browser"
  | "delivery"
  | "environments"
  | "attention";

export type DockSurface =
  | "files"
  | "agents"
  | "artifacts"
  | "review"
  | "execution"
  | "bots"
  | "terminal"
  | "diagnostics"
  | "browser"
  | "delivery"
  | "environments"
  | "attention";

export type WorkspaceRightPanelTab = Exclude<RightPanelTab, "background-tasks">;

const SURFACES: ReadonlyArray<DockSurface> = [
  "files",
  "agents",
  "artifacts",
  "review",
  "execution",
  "bots",
  "terminal",
  "diagnostics",
  "browser",
  "delivery",
  "environments",
  "attention",
] as const;

export type LayoutPane =
  | "sidebar"
  | "chat"
  | "right"
  | "files"
  | "review"
  | "agents"
  | "artifacts"
  | "terminal"
  | "diagnostics"
  | "browser";

export interface DockGroupState {
  visible: ReadonlyArray<DockSurface>;
  rightTab: RightPanelTab;
  sizes: Record<LayoutPane, number>;
  lastPaletteQuery: string;
  maximized: LayoutPane | null;
}

export interface LayoutState {
  byProject: Record<string, DockGroupState>;
  setVisible: (projectId: string, surfaces: ReadonlyArray<DockSurface>) => void;
  toggleSurface: (projectId: string, surface: DockSurface) => void;
  toggleRightPanel: (projectId: string, tab: WorkspaceRightPanelTab) => void;
  setSize: (projectId: string, pane: LayoutPane, size: number) => void;
  setRightTab: (projectId: string, tab: RightPanelTab) => void;
  setLastPaletteQuery: (projectId: string, query: string) => void;
  setMaximized: (projectId: string, pane: LayoutPane | null) => void;
  resetToDefault: (projectId: string) => void;
}

const DEFAULT_DOCK: DockGroupState = {
  visible: [],
  rightTab: "files",
  sizes: {
    sidebar: 306,
    chat: 0,
    right: 348,
    files: 320,
    review: 0,
    agents: 320,
    artifacts: 320,
    terminal: 252,
    diagnostics: 220,
    browser: 0,
  },
  lastPaletteQuery: "",
  maximized: null,
};

export function projectLayoutOrDefault(
  state: Record<string, DockGroupState>,
  projectId: string,
): DockGroupState {
  return state[projectId] ?? DEFAULT_DOCK;
}

export function readPersistedLayout(): Record<string, DockGroupState> {
  if (typeof localStorage === "undefined") return {};
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Record<string, Partial<DockGroupState>> | null;
      if (parsed && typeof parsed === "object") {
        return migrate(parsed);
      }
    }
  } catch {
  }
  return {};
}

const PREVIOUS_DEFAULTS: Partial<Record<LayoutPane, number>> = {
  sidebar: 280,
  right: 380,
  terminal: 240,
};

function currentSizes(saved: Partial<Record<LayoutPane, number>> = {}): Record<LayoutPane, number> {
  const chosen = Object.entries(saved).filter(
    ([pane, size]) => PREVIOUS_DEFAULTS[pane as LayoutPane] !== size,
  );
  return { ...DEFAULT_DOCK.sizes, ...Object.fromEntries(chosen) };
}

function migrate(raw: Record<string, Partial<DockGroupState>>): Record<string, DockGroupState> {
  const out: Record<string, DockGroupState> = {};
  for (const [projectId, partial] of Object.entries(raw)) {
    const merged: DockGroupState = {
      visible: Array.isArray(partial.visible)
        ? (partial.visible.filter((s): s is DockSurface =>
            (SURFACES as ReadonlyArray<string>).includes(s),
          ) as DockSurface[])
        : DEFAULT_DOCK.visible,
      rightTab:
        partial.rightTab === "files" ||
        partial.rightTab === "artifacts" ||
        partial.rightTab === "background-tasks" ||
        partial.rightTab === "review" ||
        partial.rightTab === "browser" ||
        partial.rightTab === "delivery" ||
        partial.rightTab === "environments" ||
        partial.rightTab === "attention"
          ? partial.rightTab
          : DEFAULT_DOCK.rightTab,
      sizes: currentSizes(partial.sizes),
      lastPaletteQuery: partial.lastPaletteQuery ?? "",
      maximized:
        typeof partial.maximized === "string" &&
        [
          "sidebar",
          "chat",
          "right",
          "files",
          "review",
          "agents",
          "artifacts",
          "terminal",
          "diagnostics",
          "browser",
        ].includes(partial.maximized)
          ? (partial.maximized as LayoutPane)
          : null,
    };
    out[projectId] = merged;
  }
  return out;
}

function persist(state: Record<string, DockGroupState>): void {
  if (typeof localStorage === "undefined") return;
  writeStored(STORAGE_KEY, JSON.stringify(state));
}

function getProject(state: Record<string, DockGroupState>, projectId: string): DockGroupState {
  return projectLayoutOrDefault(state, projectId);
}

export const useLayoutStore = create<LayoutState>((set, get) => {
  const initial = readPersistedLayout();
  return {
    byProject: initial,
    setVisible(projectId, surfaces) {
      const next = { ...get().byProject };
      next[projectId] = {
        ...getProject(next, projectId),
        visible: [...surfaces],
      };
      persist(next);
      set({ byProject: next });
    },
    toggleSurface(projectId, surface) {
      const current = getProject(get().byProject, projectId);
      const visible = current.visible.includes(surface)
        ? current.visible.filter((s) => s !== surface)
        : [...current.visible, surface];
      const next = { ...get().byProject };
      next[projectId] = { ...current, visible };
      persist(next);
      set({ byProject: next });
      if (
        surface === "files" ||
        surface === "agents" ||
        surface === "artifacts" ||
        surface === "review" ||
        surface === "browser" ||
        surface === "delivery" ||
        surface === "environments" ||
        surface === "attention"
      ) {
        useSidePanelStore.getState().setOpen(true);
        const tab: RightPanelTab = surface === "agents" ? "background-tasks" : surface;
        next[projectId] = { ...next[projectId], rightTab: tab };
        persist(next);
        set({ byProject: next });
      }
    },
    toggleRightPanel(projectId, tab) {
      const current = getProject(get().byProject, projectId);
      const isActive = current.visible.includes(tab);
      const rightSurfaces: ReadonlyArray<DockSurface> = [
        "files",
        "artifacts",
        "review",
        "browser",
        "delivery",
        "environments",
        "attention",
        "execution",
        "bots",
      ];
      const visible = isActive
        ? current.visible.filter((surface) => surface !== tab)
        : [...current.visible.filter((surface) => !rightSurfaces.includes(surface)), tab];
      const next = {
        ...get().byProject,
        [projectId]: { ...current, visible, rightTab: tab },
      };
      persist(next);
      set({ byProject: next });
      useSidePanelStore.getState().setOpen(!isActive);
    },
    setSize(projectId, pane, size) {
      const current = getProject(get().byProject, projectId);
      const next = { ...get().byProject };
      next[projectId] = {
        ...current,
        sizes: { ...current.sizes, [pane]: size },
      };
      persist(next);
      set({ byProject: next });
    },
    setRightTab(projectId, tab) {
      const current = getProject(get().byProject, projectId);
      const next = { ...get().byProject };
      next[projectId] = { ...current, rightTab: tab };
      persist(next);
      set({ byProject: next });
    },
    setLastPaletteQuery(projectId, query) {
      const current = getProject(get().byProject, projectId);
      const next = { ...get().byProject };
      next[projectId] = { ...current, lastPaletteQuery: query };
      persist(next);
      set({ byProject: next });
    },
    setMaximized(projectId, pane) {
      const current = getProject(get().byProject, projectId);
      const next = { ...get().byProject };
      next[projectId] = { ...current, maximized: pane };
      persist(next);
      set({ byProject: next });
    },
    resetToDefault(projectId) {
      const next = { ...get().byProject };
      next[projectId] = { ...DEFAULT_DOCK };
      persist(next);
      set({ byProject: next });
    },
  };
});
