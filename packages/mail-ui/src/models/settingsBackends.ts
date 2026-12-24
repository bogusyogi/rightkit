// The ports the shared settings sections need, over the mail engine's commands.
// No command clears a saved credential, reports whether the AI or translation keys are present,
// cancels a model download or removes the model; those say so instead of failing silently.
import type { ModelEntry, ModelsBackend, SecretPresence, SecretRef, SecretsBackend } from "@rightkit/settings-ui/core";
import {
  hasGoogleClientId,
  hasGoogleClientSecret,
  installSemanticModel,
  semanticIndexStatus,
  semanticSwitch,
  setAiKey,
  setGoogleClientId,
  setGoogleClientSecret,
  setTranslateKey,
  type SemanticIndexStatus,
} from "../lib/ipc.js";
import { meaningAvailable } from "../lib/semanticStatus.js";
import { saveSetting } from "../lib/settingsWriteQueue.js";
import { mailLabels } from "../lib/host.js";
import { useAppStore } from "../store/index.js";

/** Write through the serial write queue, then reconcile the store from the confirmed presence. */
async function saveCredential(
  key: string,
  write: () => Promise<void>,
  read: () => Promise<boolean>,
  apply: (set: boolean) => void,
): Promise<void> {
  let failure: unknown;
  let failed = false;
  await saveSetting({
    key,
    write,
    read,
    apply,
    onError: (e) => {
      failed = true;
      failure = e;
    },
  });
  if (failed) throw failure;
}

export type MailKeySlotId = "google-client-id" | "google-client-secret" | "ai-key" | "translate-google" | "translate-deepl";

/** `service` names the app's entries in the credential store. */
export function createMailSecrets({ service }: { service: string }) {
  const refs = {
    googleClientId: { service, account: "google-client-id" },
    googleClientSecret: { service, account: "google-client-secret" },
    aiKey: { service, account: "ai-key" },
    translateGoogle: { service, account: "translate-google" },
    translateDeepl: { service, account: "translate-deepl" },
  } satisfies Record<string, SecretRef>;
  const same = (a: SecretRef, b: SecretRef) => a.service === b.service && a.account === b.account;

  const backend: SecretsBackend = {
    async presence(asked) {
      return Promise.all(
        asked.map(async (ref): Promise<SecretPresence> => {
          try {
            if (same(ref, refs.googleClientId)) return (await hasGoogleClientId()) ? "present" : "absent";
            if (same(ref, refs.googleClientSecret)) return (await hasGoogleClientSecret()) ? "present" : "absent";
          } catch {
            /* fall through to unknown */
          }
          return "unknown";
        }),
      );
    },
    async set(ref, value) {
      const store = useAppStore.getState();
      if (same(ref, refs.googleClientId)) {
        return saveCredential("google_client_id", () => setGoogleClientId(value), hasGoogleClientId, store.setClientIdSet);
      }
      if (same(ref, refs.googleClientSecret)) {
        return saveCredential(
          "google_client_secret",
          () => setGoogleClientSecret(value),
          hasGoogleClientSecret,
          store.setClientSecretSet,
        );
      }
      if (same(ref, refs.aiKey)) {
        await setAiKey(value);
        store.showUndo(mailLabels().aiKeySaved, [], "");
        return;
      }
      if (same(ref, refs.translateGoogle)) await setTranslateKey("google", value);
      else if (same(ref, refs.translateDeepl)) await setTranslateKey("deepl", value);
      else throw new Error(mailLabels().secretUnknown);
      store.showUndo(mailLabels().translateKeySaved, [], "");
    },
    async clear() {
      throw new Error(mailLabels().secretCannotClear);
    },
  };
  /**
   * The key slots to show, in order, with the host's words for each. `googleClient`: the build signs in
   * with a client the user supplies. `providers`: the AI and translation surfaces are on.
   */
  function keySlots<W extends object>(
    words: Record<MailKeySlotId, W>,
    show: { googleClient: boolean; providers: boolean },
  ): Array<W & { id: MailKeySlotId; ref: SecretRef }> {
    const slots: [MailKeySlotId, SecretRef, boolean][] = [
      ["google-client-id", refs.googleClientId, show.googleClient],
      ["google-client-secret", refs.googleClientSecret, show.googleClient],
      ["ai-key", refs.aiKey, show.providers],
      ["translate-google", refs.translateGoogle, show.providers],
      ["translate-deepl", refs.translateDeepl, show.providers],
    ];
    return slots.flatMap(([id, ref, shown]) => (shown ? [{ ...words[id], id, ref }] : []));
  }

  return { refs, backend, keySlots };
}

const SEMANTIC_MODEL_ID = "semantic-embedding";
const POLL_MS = 1000;

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function modelEntry(status: SemanticIndexStatus, modelId: string): ModelEntry {
  const base = {
    id: modelId,
    label: mailLabels().modelName,
    description: mailLabels().modelDescription,
  };
  if (typeof status.installing === "number") return { ...base, state: "downloading", progress: status.installing };
  switch (status.state) {
    case "ready":
    case "indexing":
      return { ...base, state: "installed", active: true, removable: false };
    case "error":
      return {
        ...base,
        state: "error",
        error: {
          code: status.error_code ?? "error",
          message: mailLabels().modelIndexingStopped(status.error_code ?? null),
        },
      };
    case "runtime_missing":
      return { ...base, state: "missing", fit: { kind: "unsupported", reasons: [mailLabels().modelUnsupported] } };
    case "model_missing":
      return status.can_install
        ? { ...base, state: "missing" }
        : { ...base, state: "missing", fit: { kind: "unqualified", reasons: [mailLabels().modelNoSource] } };
    case "off":
    default:
      return status.model_installed
        ? { ...base, state: "installed", active: false, removable: false }
        : { ...base, state: "missing" };
  }
}

/** The one local model, meaning search. */
export function createSemanticModelsBackend(): ModelsBackend {
  let modelId = SEMANTIC_MODEL_ID;
  const read = async (): Promise<ModelEntry> => {
    const [sw, status] = await Promise.all([semanticSwitch(), semanticIndexStatus()]);
    modelId = sw.embed_model_id || SEMANTIC_MODEL_ID;
    useAppStore.getState().setMeaningReady(meaningAvailable(status));
    return modelEntry(status, modelId);
  };
  return {
    list: async () => [await read()],
    async install() {
      await installSemanticModel();
    },
    async cancel() {
      throw new Error(mailLabels().modelCannotCancel);
    },
    async remove() {
      throw new Error(mailLabels().modelCannotRemove);
    },
    async subscribe(handler) {
      const tick = () => void read().then(handler, (e) => console.warn("model status", errorText(e)));
      const id = window.setInterval(tick, POLL_MS);
      return () => window.clearInterval(id);
    },
  };
}
