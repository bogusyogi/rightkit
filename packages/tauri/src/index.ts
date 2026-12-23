export {
  TauriCommandError,
  declaredTauriCommandNames,
  defineTauriCommands,
  missingTauriHandlers,
  tauriHandlerCommandNames,
} from './commands.js';
export {
  NATIVE_FETCH_MESSAGES,
  NativeFetchError,
  RIGHTKIT_FETCH_COMMAND,
  createNativeFetch,
} from './fetch.js';
export type { NativeFetchErrorCode, NativeFetchOptions } from './fetch.js';
export { declaredTauriEventNames, defineTauriEvents } from './events.js';
export { createRendererEventBridge, mapListenRoutes } from './renderer-events.js';
export type {
  RendererEvent,
  RendererEventBridge,
  RendererEventBridgeConfig,
  RendererEventCallback,
  RendererEventEnvelope,
} from './renderer-events.js';
export { handOverLegacyStorage } from './legacy-storage.js';
export type { LegacyStorage, LegacyStorageHandOverConfig } from './legacy-storage.js';
export type {
  DefineTauriEventsConfig,
  TauriEventNames,
  TauriListen,
  TauriSubscribe,
  TauriUnlisten,
} from './events.js';
export type {
  DefineTauriCommandsConfig,
  TauriCommandClient,
  TauriCommandEntry,
  TauriCommandFn,
  TauriCommandMap,
  TauriCommandSpec,
} from './commands.js';

export {
  createRightKitTauriClient,
  logsOnlyRightKitTauriCommands,
  standardRightKitDeviceGetOrCreate,
  standardRightKitTauriCommands,
} from './client.js';
export type {
  Invoke,
  RightKitTauriAdapterConfig,
  RightKitTauriAppConfig,
  RightKitTauriClient,
  RightKitTauriClientConfig,
  RightKitTauriCommands,
} from './client.js';

// Deprecated in 0.4.0, removed in 0.5.0: per-app constructors and the per-app config table.
export {
  createCodeRightTauriClient,
  createHeardRightTauriClient,
  createMailRightTauriClient,
  createRightSuiteAppTauriClient,
  createScrapeRightTauriClient,
  createViewRightTauriClient,
  rightSuiteTauriAppConfigs,
} from './deprecated-app-clients.js';
export { createInvoke, type InvokeOptions } from './invoke.js';
