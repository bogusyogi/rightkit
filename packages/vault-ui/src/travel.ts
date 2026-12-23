/**
 * Travel mode, as the engine serves it (`vault.travel.*`, window-only). Collections are moved into a folder the person
 * picks; sync stays off until they are back. The client names the calls and their shapes only.
 */
import type { EngineCall } from "./engine.js";

/** The commands of the travel client. */
export type TravelCommand = "vault.travel.leave" | "vault.travel.return" | "vault.travel.status";

export interface TravelStatus {
  /** True while any collection is away from this device. */
  away: boolean;
  /** The ids of the collections that are away. */
  collections: string[];
}

export interface TravelLeft {
  /** One entry per collection that left: its id and the file it was written to. */
  away: { collection: string; file: string }[];
  /** True when this device's sync state went to the folder with them. */
  sync_state: boolean;
}

export interface TravelReturned {
  /** The ids of the collections that came back. */
  returned: string[];
  /** The ids still away after this call. */
  away: string[];
}

export function createTravelClient(call: EngineCall<TravelCommand>) {
  return {
    status: () => call<TravelStatus>("vault.travel.status"),
    /** `folder` must be a full path to a folder that exists. `collections` must not be empty. */
    leave: (folder: string, collections: string[]) => call<TravelLeft>("vault.travel.leave", { folder, collections }),
    /** Brings back whatever the folder holds for this vault. */
    back: (folder: string) => call<TravelReturned>("vault.travel.return", { folder }),
  };
}

export type TravelClient = ReturnType<typeof createTravelClient>;

/** The collections that are still on this device. */
export const travelAvailable = <C extends { id: string }>(collections: readonly C[], away: readonly string[]): C[] =>
  collections.filter((c) => !away.includes(c.id));

export const toggleChosen = (chosen: readonly string[], id: string, on: boolean): string[] => {
  const others = chosen.filter((x) => x !== id);
  return on ? [...others, id] : others;
};

/** What `leave` takes, or undefined when there is no folder or no chosen collection is still on this device. */
export function travelLeaveRequest(
  folder: string,
  chosen: readonly string[],
  available: readonly { id: string }[],
): { folder: string; collections: string[] } | undefined {
  const collections = chosen.filter((id) => available.some((c) => c.id === id));
  const path = folder.trim();
  return collections.length === 0 || path === "" ? undefined : { folder: path, collections };
}
