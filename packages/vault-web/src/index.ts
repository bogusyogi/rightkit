// @rightkit/vault-web: the browser vault client. The app supplies the wasm bindings, the worker script and the store
// backend; this package supplies the typed boundary, the ciphertext-only store, the worker's command set, the pairing and
// recovery enrollment, the passkey (PRF) boundary and the auto-lock controller. It has no theme or UI. In the enrollment
// modules every sentence, database name, relying-party name and origin comes in as a parameter.
export * from "./types.js";
export * from "./envelope-json.js";
export * from "./wasm.js";
export * from "./store.js";
export * from "./idb.js";
export * from "./memory-backend.js";
export * from "./protocol.js";
export * from "./client.js";
export * from "./trusted-worker.js";
export * from "./worker.js";
export * from "./sync-fetch.js";
export * from "./auto-lock.js";
export * from "./origins.js";
export type { Observable } from "./observable.js";
export * from "./session.js";
export * from "./sync-pass.js";
export * from "./draft.js";
export * from "./item-form.js";
export * from "./item-pane.js";
export * from "./ui-adapters.js";
export * from "./cloudflare-setup-relay.js";
export * from "./cloudflare-setup.js";

// Enrollment: pairing a browser as a new device, recovery sign-in, the roster pin, the passkey (PRF) record. Named
// exports, because the enrollment modules share some names with the vault's (`LIMITS`).
export { ENROLL_ERROR_CODES, EnrollError, isEnrollErrorCode, type EnrollCopy, type EnrollErrorCode, describeEnrollError } from "./enroll/errors.js";
export { ENROLL_LIMITS, type PairStep, type PrfRecord, type RosterState } from "./enroll/types.js";
export type { EnrollCommandMap, EnrollCommandName, EnrollReply, EnrollReady, EnrollRequest, EnrollStatus, PrfCreateOptions } from "./enroll/protocol.js";
export { bindEnrollWasm, type EnrollCoreHandle, type EnrollCoreStatic, type EnrollWasm, type EnrollWasmBindings, type PairingHandle, type ProofHandle, type RosterVerdict } from "./enroll/wasm.js";
export { type EnrollDatabase } from "./enroll/store.js";
export { normalizeSyncOrigin, requireSyncOrigin } from "./enroll/transport.js";
export { assertPrf, createPrfCredential, webauthnAvailable } from "./enroll/webauthn.js";
export { EnrollCallError, EnrollClient, type EnrollClientOptions } from "./enroll/client.js";
export { createRevocation, type Reconciled, type ReconcileReply, type Revocation } from "./enroll/revocation.js";
export { RECOVERY_FINISH_STEPS, RecoveryAttempt, finishRecovery, type AttemptSteps, type FinishOutcome, type FinishReport, type PreparedEntry } from "./enroll/recovery.js";
export { startEnrollWorker, type EnrollWorkerDeps, type EnrollWorkerScope } from "./enroll/worker.js";
export { enrollPrf, type PrfEnrollment } from "./enroll/prf.js";
export { createPairing, type Pairing, type PairingFields, type PairingOptions, type PairingScreen, type PairingState } from "./enroll/pairing.js";
export { createRecovery, createRecoveryFinishing, type Recovery, type RecoveryFields, type RecoveryFinishing, type RecoveryFinishingOptions, type RecoveryFinishStage, type RecoveryFinishState, type RecoveryOptions, type RecoveryStage, type RecoveryState } from "./enroll/recovery-flow.js";
export { createRevokedGate, type RevokedGate, type RevokedGateOptions, type RevokedGateState } from "./enroll/revoked-gate.js";
export { createPrfPanel, type PrfPanel, type PrfPanelFields, type PrfPanelOptions, type PrfPanelState } from "./enroll/prf-panel.js";
export { createPrfUnlock, type PrfUnlock, type PrfUnlockOptions, type PrfUnlockState } from "./enroll/prf-unlock.js";
