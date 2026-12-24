import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useDismiss } from "@rightkit/platform-ui/headless";
import type { ConductorOption } from "@rightkit/agent-ui-core/lib/conductorOptions";
import { useMenuNavigation } from "./useMenuNavigation.js";

/** Whether a conductor row opens a submenu of models instead of being chosen itself. */
export function conductorHasModels(option: ConductorOption): boolean {
  return option.available && (option.models?.length ?? 0) > 0;
}

/**
 * How a conductor's row reads: whether it is the active one, whether it has a submenu and whether that is open, and why
 * it cannot be used when it cannot.
 */
export function conductorRowState(option: ConductorOption, activeConductor: string, expandedKind: string | null) {
  const hasModels = conductorHasModels(option);
  return {
    selected: option.kind === activeConductor,
    hasModels,
    expanded: hasModels && expandedKind === option.kind,
    unavailableReason: option.available ? null : (option.unavailableReason ?? null),
  };
}

/**
 * Open state, focus and dismissal of the composer's model, effort and permission menus. Elements
 * inside `[data-composer-menu]` or a popover count as inside. `extra` is one more host disclosure
 * that Escape and outside presses close.
 */
export function useComposerMenus({
  supportsThinkingLevels,
  conductorOptions,
  hasConcreteCatalogModels,
  onDismissMenus,
  extra,
}: {
  supportsThinkingLevels: boolean;
  conductorOptions: ConductorOption[];
  hasConcreteCatalogModels: boolean;
  onDismissMenus: () => void;
  extra?: { open: boolean; close: () => void };
}) {
  const [showModelMenu, setShowModelMenu] = useState(false);
  const [showEffortMenu, setShowEffortMenu] = useState(false);
  const [showPermissionMenu, setShowPermissionMenu] = useState(false);
  // The conductor row whose model submenu is open.
  const [expandedConductorKind, setExpandedConductorKind] = useState<string | null>(null);
  // A concrete catalog model replaces the conductor list, the native models, the account picker and the submenu.
  const showConductorMenu = !hasConcreteCatalogModels;
  // Derived, so a conductor that loses its models cannot leave an orphaned submenu.
  const expandedFlyout = showConductorMenu
    ? conductorOptions.find((option) => option.kind === expandedConductorKind && conductorHasModels(option))
    : undefined;
  const modelPickerTriggerRef = useRef<HTMLButtonElement | null>(null);
  const modelMenuRef = useRef<HTMLDivElement | null>(null);
  const flyoutMenuRef = useRef<HTMLDivElement | null>(null);
  const effortPickerTriggerRef = useRef<HTMLButtonElement | null>(null);
  const permissionTriggerRef = useRef<HTMLButtonElement | null>(null);
  const usageDetailsRef = useRef<HTMLDetailsElement | null>(null);

  // The submenu is its own panel. Popover focuses the panel, so move focus to its first row.
  useEffect(() => {
    if (!expandedFlyout) return;
    flyoutMenuRef.current
      ?.querySelector<HTMLButtonElement>('[role^="menuitem"]:not(:disabled)')
      ?.focus();
  }, [expandedFlyout]);

  const { onMenuKeyDown: onModelMenuKeyDown, focusEdge } = useMenuNavigation(
    showModelMenu,
    modelMenuRef,
    flyoutMenuRef,
  );

  const openModelMenu = (edge: "first" | "last" = "first") => {
    setShowEffortMenu(false);
    focusEdge(edge);
    setShowModelMenu(true);
  };
  const closeModelMenu = (restoreFocus = true) => {
    if (restoreFocus) modelPickerTriggerRef.current?.focus();
    setShowModelMenu(false);
  };
  /** A press outside the model menu closes it, unless its model flyout is open over it. */
  const dismissModelMenu = () => {
    if (!expandedFlyout) closeModelMenu(false);
  };

  /** Without a usable model the menu would have nothing to choose, so `onNoModel` runs instead. */
  const toggleModelMenu = (modelUnavailable: boolean, onNoModel: () => void) => {
    if (showModelMenu) closeModelMenu(false);
    else if (modelUnavailable && !hasConcreteCatalogModels) onNoModel();
    else openModelMenu();
  };
  const pressConductor = (option: ConductorOption, choose: (kind: ConductorOption["kind"]) => void) => {
    if (!option.available) return;
    if (conductorHasModels(option)) setExpandedConductorKind((current) => (current === option.kind ? null : option.kind));
    else choose(option.kind);
  };
  /** Pointing at or focusing a row opens its submenu, when it has one. */
  const openConductorModels = (option: ConductorOption) => {
    if (conductorHasModels(option)) setExpandedConductorKind(option.kind);
  };
  const togglePermissionMenu = () => setShowPermissionMenu((open) => !open);
  /** A pick is applied and closes its menu. */
  const choosePermissionMode = <Mode,>(mode: Mode, choose: (mode: Mode) => void) => {
    choose(mode);
    setShowPermissionMenu(false);
  };
  const chooseEffort = <Effort,>(effort: Effort, choose: (effort: Effort) => void) => {
    choose(effort);
    setShowEffortMenu(false);
  };
  const toggleEffortMenu = () => {
    setShowModelMenu(false);
    setShowEffortMenu((open) => !open);
  };

  function onModelTriggerKeyDown(event: KeyboardEvent) {
    if (event.key === "ArrowDown" && !showModelMenu) {
      event.preventDefault();
      openModelMenu("first");
    } else if (event.key === "ArrowUp" && !showModelMenu) {
      event.preventDefault();
      openModelMenu("last");
    } else if ((event.key === "Enter" || event.key === " ") && !showModelMenu) {
      event.preventDefault();
      openModelMenu("first");
    } else if (event.key === "Escape" && showModelMenu) {
      event.preventDefault();
      closeModelMenu();
    }
  }

  function onEffortTriggerKeyDown(event: KeyboardEvent) {
    if (event.key === "ArrowDown" && !showEffortMenu) {
      event.preventDefault();
      setShowModelMenu(false);
      setShowEffortMenu(true);
    } else if (event.key === "Escape" && showEffortMenu) {
      event.preventDefault();
      setShowEffortMenu(false);
      requestAnimationFrame(() => effortPickerTriggerRef.current?.focus());
    }
  }

  function dismissMenus(restoreFocus = true) {
    const hadModel = showModelMenu;
    const hadEffort = showEffortMenu;
    const hadPermission = showPermissionMenu;
    setShowModelMenu(false);
    setShowEffortMenu(false);
    setShowPermissionMenu(false);
    extra?.close();
    if (usageDetailsRef.current) usageDetailsRef.current.open = false;
    onDismissMenus();
    // A keyboard user who pressed Escape lands back on the control they invoked.
    if (!restoreFocus) return;
    if (hadModel) modelPickerTriggerRef.current?.focus();
    else if (hadEffort) effortPickerTriggerRef.current?.focus();
    else if (hadPermission) permissionTriggerRef.current?.focus();
  }

  const anyMenuOpen = showModelMenu || showEffortMenu || showPermissionMenu;
  useDismiss(
    (reason, event) => {
      if (reason === "escape" && (anyMenuOpen || extra?.open)) {
        event.preventDefault();
        event.stopPropagation();
      }
      // Focus leaving an open popover closes it without stealing focus back.
      if (reason === "focus") {
        if (anyMenuOpen) dismissMenus(false);
        return;
      }
      dismissMenus();
    },
    {
      outside: "mousedown",
      onFocusOut: true,
      isInside: (target) =>
        target instanceof Element &&
        (target.closest("[data-composer-menu]") != null || target.closest(".rk-popover") != null),
      preventDefault: false,
      stopPropagation: false,
    },
  );

  useEffect(() => {
    if (!supportsThinkingLevels) setShowEffortMenu(false);
  }, [supportsThinkingLevels]);

  // Closing the model menu also collapses its submenu.
  useEffect(() => {
    if (!showModelMenu) setExpandedConductorKind(null);
  }, [showModelMenu]);

  return {
    showModelMenu,
    setShowModelMenu,
    showEffortMenu,
    setShowEffortMenu,
    showPermissionMenu,
    setShowPermissionMenu,
    expandedConductorKind,
    setExpandedConductorKind,
    expandedFlyout,
    showConductorMenu,
    modelPickerTriggerRef,
    modelMenuRef,
    flyoutMenuRef,
    effortPickerTriggerRef,
    permissionTriggerRef,
    usageDetailsRef,
    openModelMenu,
    closeModelMenu,
    dismissModelMenu,
    toggleModelMenu,
    pressConductor,
    openConductorModels,
    togglePermissionMenu,
    choosePermissionMode,
    chooseEffort,
    toggleEffortMenu,
    onModelMenuKeyDown,
    onModelTriggerKeyDown,
    onEffortTriggerKeyDown,
  };
}
