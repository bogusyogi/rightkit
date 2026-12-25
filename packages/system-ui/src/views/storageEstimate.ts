import { bytes } from "../api.js";
import { type SystemLabels } from "../labels.js";

export const upTo = (t: { storage: Pick<SystemLabels["storage"], "upToLabel"> }, n: number, partial = false) => `${partial ? "≥ " : t.storage.upToLabel}${bytes(n)}`;
