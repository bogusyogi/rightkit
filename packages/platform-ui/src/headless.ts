/**
 * Headless entry: pure helpers and React hooks with no native detection. Nothing here imports
 * `@tauri-apps/plugin-os`, so apps without the plugin (or with no Tauri at all) can use it freely.
 */
export {
  formatChord,
  normalizePlatform,
  platformInitializationScript,
  type FormatChordOptions,
  type Platform,
} from "./format.js";
export {
  floatingPanelStyle,
  fitToViewport,
  type FitToViewportInput,
  type FitToViewportResult,
  type FloatingPanelInput,
  type FloatingPanelStyle,
} from "./geometry.js";
export * from "./toast.js";
export { blockNativeContextMenu } from "./context-menu.js";
export { mmss, relativeTimeFrom } from "./time.js";
export { formatUnixDate, formatUnixDateTime } from "./stamp.js";
export {
  isMacPttKeyEvent,
  isWindowsPttKeyEvent,
  pushToTalkChord,
  pushToTalkCopy,
  pushToTalkKeyName,
  pushToTalkSendGesture,
  type PushToTalkLabels,
} from "./ptt.js";
export { attachFocusTrap, resolveReturnFocus, trackFocusHistory, useFocusTrap, useLatest, useModalDismiss, type FocusTrapOptions, type ReturnFocusTarget } from "./focus.js";
export { attachDismiss, useDismiss, type DismissConfig, type DismissOptions, type DismissReason, type OutsidePress } from "./dismiss.js";
export {
  createExitTransition,
  useExitTransition,
  type ExitPhase,
  type ExitState,
  type ExitTransition,
  type ExitTransitionOptions,
} from "./exit.js";
export {
  clampIndex,
  moveIndex,
  readIndex,
  selectByPointer,
  typeaheadMatch,
  useListNavigation,
  type ListMove,
  type ListNavState,
  type ListNavigation,
  type ListNavigationOptions,
  pagedIndex,
  scrollToRow,
  useWindowedList,
  windowRange,
  windowTabStop,
  type WindowedListOptions,
} from "./list.js";
export { matchScore, rankCommands, rankItems, type Rankable, type RankOptions } from "./rank.js";
export {
  placeTooltip,
  tooltipTextFor,
  useHoverTooltip,
  type TooltipBox,
  type TooltipPlacementOptions,
  type UseHoverTooltipOptions,
} from "./hover-tooltip.js";
