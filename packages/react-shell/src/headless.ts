/**
 * `@rightkit/react-shell/headless`: behaviour-only controls for hosts that keep their own markup, classes and styles.
 * Imports only `react` and `@rightkit/platform-ui/headless`; no stylesheet and no styled component.
 */
export { useToggle, useSegmentedControl } from "./react/headless.js";
export type {
  HeadlessToggleProps,
  UseToggleOptions,
  HeadlessSegmentedOption,
  HeadlessSegmentedMode,
  UseSegmentedControlOptions,
  HeadlessSegmentedGroupProps,
  HeadlessSegmentedOptionProps,
  HeadlessSegmentedControl,
} from "./react/headless.js";

export { playTone, playStateCue, dictationCueFor, type ToneSpec, type PlayCueOptions, type DictationCue } from "./tone.js";
export { dictationErrorRules, type DictationErrorSentences } from "./dictation-errors.js";
export { useTabList } from "./tab-list.js";
export {
  useHubMode,
  useHubNavigation,
  useHubSection,
  useHubSettings,
  type UseHubModeOptions,
  type UseHubNavigationOptions,
  type UseHubSectionOptions,
  type UseHubSettingsOptions,
} from "./hub-navigation.js";

export {
  featureReelControlState,
  featureReelReducedMotionChanged,
  initialFeatureAutoAdvance,
  initialFeatureReelPlayback,
  setFeatureReelTransientPause,
  shouldFeatureReelAutoAdvance,
  toggleFeatureReelAutoAdvance,
  useFeatureReelPlayback,
  useFeatureReelFrame,
  useFeatureReelPreload,
  preloadImagesWhenIdle,
  type FeatureReelControlLabels,
  type FeatureReelPlayback,
  type UseFeatureReelFrameOptions,
  type PreloadImagesOptions,
} from "./feature-reel.js";
export {
  DEFAULT_LIST_VIEW,
  LIST_SHOWS,
  arrangeList,
  needsYouCount,
  useConversationList,
  type ListItem,
  type ListRow,
  type ListShow,
  type ListSort,
  type ListView,
  type RowFlags,
  type RowState,
  type ShownRow,
} from "./conversation-list.js";
export { focusConnectedOrPageDestination, focusPageDestination, type FocusPageOptions } from "./focus-page.js";
export { useHashRoute, useHashTarget, type UseHashRouteOptions } from "./hash-route.js";
export {
  DEFAULT_SPLASH_STALL_SECS,
  splashMessageForWait,
  useSplashClock,
  useSplashStall,
  useSplashWallpaper,
  useTickingValue,
  formatMenuBarClock,
  formatTaskbarClock,
  type ClockFormatOptions,
  type SplashStage,
  type SplashStatus,
  type UseSplashStallOptions,
} from "./splash.js";
export { ignoreHeldEnter } from "./held-key.js";
export { useForcedTheme, type ForcedThemeHooks } from "./forced-theme.js";
export { createFieldStore, useField, type FieldStore } from "./field-store.js";
export { createErrorHumanizer, humanizeError, type ErrorRule, type HumanizeErrorOptions } from "./humanize-error.js";
export { usePaletteFocusRestore, type UsePaletteFocusRestoreOptions } from "./palette-focus-restore.js";
export {
  useHubSetupGate,
  useStartupRead,
  useStateCues,
  useThemeChoiceSave,
  useWindowCustomEvent,
  type StateCueSource,
  type UseHubSetupGateOptions,
  type UseStartupReadOptions,
  type UseThemeChoiceSaveOptions,
} from "./hub-boot.js";
export {
  buildCatalogView,
  catalogHasNoMatch,
  useCatalogView,
  useLoadedList,
  useLoadedListState,
  filterNames,
  type LoadedList,
  type CatalogEntryLike,
  type CatalogView,
  type CatalogViewOptions,
} from "./catalog-view.js";
