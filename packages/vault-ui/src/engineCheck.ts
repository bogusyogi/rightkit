/** The engine health check (`doctor`): the call and the reply a window holds. */
import { useState, useSyncExternalStore } from "react";
import type { EngineCall } from "./engine.js";
import { createStore } from "./requestQueue.js";

/** The command of the health check. */
export type DoctorCommand = "doctor";

export function createDoctorClient(call: EngineCall<DoctorCommand>) {
  return {
    /** The engine's reply as text. */
    check: async (): Promise<string> => JSON.stringify(await call<unknown>("doctor")),
  };
}

export type DoctorClient = ReturnType<typeof createDoctorClient>;

export function createDoctor(client: DoctorClient) {
  const store = createStore({ reply: "" });
  return {
    getState: store.get,
    subscribe: store.subscribe,
    /** Rejects when the engine does not answer; the last reply stays. */
    run: async (): Promise<void> => store.set({ reply: await client.check() }),
  };
}

/** `createDoctor` for a React host. `client` is read once. `reply` is empty until the engine has answered. */
export function useDoctor(client: DoctorClient) {
  const [doctor] = useState(() => createDoctor(client));
  const state = useSyncExternalStore(doctor.subscribe, doctor.getState);
  return { ...state, run: doctor.run };
}
