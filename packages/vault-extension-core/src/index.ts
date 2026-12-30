// Public entry point. The rules are Rust, compiled to WebAssembly (`loadCore`). startBackground (background.ts) and startPageAgent (page.ts) drive an extension
// through the browser ports the app passes in; the app renders every string it shows.

export * from "./frames.js";
export * from "./lockdown.js";
export * from "./pending.js";
export * from "./pendingSave.js";
export * from "./secret.js";
export * from "./accounts.js";
export * from "./forms.js";
export * from "./login.js";
export {
  type FormBinding,
  type FillInput,
  type PlanStep,
  type PreviewItem,
  type FillPlan,
  type PlanVerdict,
  type GuardVerdict,
  checkBinding,
  guardForm,
  bindingUnchanged,
  bindingMatchesTarget,
  plainText,
} from "./plan.js";
export { type CardSelection, type CardLabels, planCardFill } from "./card.js";
export { type AddressSelection, type AddressLabels, planAddressFill } from "./address.js";
export * from "./generate.js";
export * from "./siteRules.js";
export * from "./refusal.js";
export * from "./host.js";
export * from "./signer.js";
export * from "./fill.js";
export * from "./page.js";
export * from "./pageJudge.js";
export { loadCore, loadCoreSync } from "./loader.js";
export * from "./wire.js";
export * from "./background.js";
export * from "./popup.js";
export * from "./popupVault.js";
