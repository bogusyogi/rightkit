/**
 * A value generator over the engine: passwords, passphrases and user names, and the values the owner chose to keep. The
 * engine makes every value. Passwords and passphrases are copied as secrets; a user name is not one. Outcomes come out as
 * reasons; the app words them.
 */
import { useEffect, useState, useSyncExternalStore } from "react";
import type { GeneratedKind, GeneratorClient, GeneratorMode, KeptClient, KeptValue, UsernameStyle } from "./generated.js";
import type { ViewGuard } from "./records.js";
import { useTimedSecret } from "./reveal.js";
import type { VaultClient } from "./vault.js";

/** The longest passphrase separator the engine takes, in characters. */
export const MAX_SEPARATOR_CHARS = 4;

/** The password lengths a window offers. The engine also takes longer ones. */
export const PASSWORD_LENGTH_LIMITS = { min: 8, max: 64 } as const;

/** The passphrase word counts the engine takes. */
export const PASSPHRASE_WORD_LIMITS = { min: 3, max: 12 } as const;

/** The PIN digit counts the engine takes. */
export const PIN_LENGTH_LIMITS = { min: 4, max: 12 } as const;

/** Passwords, passphrases and PINs are secrets: masked until shown and copied as secrets. A user name is not one. */
export const isSecretMode = (mode: GeneratorMode): boolean => mode !== "username";

export interface GeneratorSettings {
  mode: GeneratorMode;
  length: number;
  lower: boolean;
  upper: boolean;
  digits: boolean;
  symbols: boolean;
  words: number;
  separator: string;
  capitalize: boolean;
  addDigit: boolean;
  pinLength?: number;
  style: UsernameStyle;
}

/** What a generator opens with. */
export const DEFAULT_GENERATOR_SETTINGS: Readonly<GeneratorSettings> = {
  mode: "password",
  length: 24, lower: true, upper: true, digits: true, symbols: true,
  words: 6, separator: "-", capitalize: false, addDigit: false,
  pinLength: 6,
  style: "words",
};

export interface GeneratorSources {
  vault: Pick<VaultClient, "generate">;
  /** Makes passphrases, PINs and user names. A host with passwords only leaves it out and never changes `mode`. */
  generators?: Pick<GeneratorClient, "passphrase" | "username"> & Partial<Pick<GeneratorClient, "pin">>;
  /** Keeps chosen values. A host without a store leaves it out: nothing is listed, and `keep` does nothing. */
  kept?: KeptClient;
  guard: ViewGuard;
  /** For a user name, which is not a secret. */
  copyText?: (value: string) => Promise<void>;
  copySecret: (value: string) => Promise<void>;
  /** What the generator opens with. */
  initial: GeneratorSettings;
}

/** Where revealed values are held and dropped, `useTimedSecret` in a React host. */
export interface GeneratorReveal {
  hideValue: () => void;
  showKept: (value: string) => void;
  hideKept: () => void;
}

export interface GeneratorState {
  settings: GeneratorSettings;
  generated: { value: string; bits?: number } | undefined;
  /** A password with every character class off: nothing is asked of the engine. */
  noClass: boolean;
  keptValues: readonly KeptValue[] | undefined;
  revealedId: string | undefined;
  error: "generate" | "keep" | "copy" | undefined;
  /** What the guard said about the last refused `generate`. */
  errorDetail?: string;
  keptError: "list" | "show" | "change" | undefined;
  note: "copied" | "copiedSecret" | "kept" | "forgotten" | "cleared" | undefined;
  /** The question before clearing every kept value is open. */
  clearAsk: boolean;
}

/** The value a form may take over: a made password or passphrase. */
export const usableValue = ({ settings, generated }: Pick<GeneratorState, "settings" | "generated">): string | undefined =>
  isSecretMode(settings.mode) ? generated?.value : undefined;

const noClassIn = (s: GeneratorSettings) => s.mode === "password" && !s.lower && !s.upper && !s.digits && !s.symbols;

export function createGenerator({ vault, generators, kept, guard, copyText, copySecret, initial }: GeneratorSources, reveal: GeneratorReveal) {
  let state: GeneratorState = {
    settings: initial,
    generated: undefined,
    noClass: noClassIn(initial),
    keptValues: undefined,
    revealedId: undefined,
    error: undefined,
    keptError: undefined,
    note: undefined,
    clearAsk: false,
  };
  const listeners = new Set<() => void>();
  let ticket = 0;
  // Moves on every stop, so a kept value that arrives after it is not shown.
  let run = 0;
  const set = (patch: Partial<GeneratorState>) => {
    state = { ...state, ...patch };
    for (const listener of listeners) listener();
  };

  const make = async (s: GeneratorSettings): Promise<{ value: string; bits?: number }> => {
    if (s.mode === "password") {
      return { value: await vault.generate({ length: s.length, lower: s.lower, upper: s.upper, digits: s.digits, symbols: s.symbols }) };
    }
    if (!generators) throw new Error("This host makes passwords only.");
    if (s.mode === "passphrase") {
      const made = await generators.passphrase({ words: s.words, separator: s.separator, capitalize: s.capitalize, number: s.addDigit });
      return { value: made.value, bits: made.entropy_bits };
    }
    if (s.mode === "pin") {
      if (!generators.pin) throw new Error("This host does not generate PINs.");
      return { value: await generators.pin({ length: s.pinLength }) };
    }
    return { value: await generators.username(s.style) };
  };

  const generate = async () => {
    const mine = ++ticket;
    set({ error: undefined, note: undefined });
    reveal.hideValue();
    if (state.noClass) {
      set({ generated: undefined });
      return;
    }
    const next = await guard(() => make(state.settings), (errorDetail) => set({ error: "generate", errorDetail }));
    if (mine === ticket && next !== undefined) set({ generated: next });
  };

  const loadKept = async () => {
    if (!kept) return;
    const list = await guard(() => kept.list(), () => set({ keptError: "list" }));
    if (list !== undefined) set({ keptError: undefined, keptValues: list });
  };

  const unreveal = () => {
    reveal.hideKept();
    set({ revealedId: undefined });
  };

  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** Makes the first value and lists the kept ones. Returns the stop, which drops the made value. */
    start: () => {
      void generate();
      void loadKept();
      return () => {
        ticket += 1;
        run += 1;
        state = { ...state, generated: undefined, revealedId: undefined };
      };
    },
    generate,
    /** Changes settings and, when one differs, asks for a new value. A change of mode drops the old value at once. */
    change: (patch: Partial<GeneratorSettings>) => {
      // Choosing a mode closes the clear question.
      if (patch.mode !== undefined && state.clearAsk) set({ clearAsk: false });
      const names = Object.keys(patch) as (keyof GeneratorSettings)[];
      if (names.every((name) => patch[name] === state.settings[name])) return;
      const settings = { ...state.settings, ...patch };
      if (settings.mode !== state.settings.mode) set({ generated: undefined });
      set({ settings, noClass: noClassIn(settings) });
      void generate();
    },
    copy: () => {
      if (state.generated === undefined) return;
      const { value } = state.generated;
      const secret = isSecretMode(state.settings.mode);
      void guard(async () => {
        await (secret ? copySecret(value) : (copyText ?? copySecret)(value));
        set({ note: secret ? "copiedSecret" : "copied" });
      }, () => set({ error: "copy" }));
    },
    keep: () => {
      if (!kept || state.generated === undefined) return;
      const { value } = state.generated;
      const kind: GeneratedKind = state.settings.mode === "pin" ? "password" : state.settings.mode;
      void guard(async () => {
        await kept.keep(kind, value);
        set({ note: "kept" });
        await loadKept();
      }, () => set({ error: "keep" }));
    },
    show: async (id: string) => {
      if (!kept) return;
      const mine = run;
      const value = await guard(() => kept.reveal(id), () => set({ keptError: "show" }));
      if (value === undefined || mine !== run) return;
      set({ revealedId: id });
      reveal.showKept(value);
    },
    forget: (id: string) => {
      if (!kept) return;
      void guard(async () => {
        await kept.forget(id);
        if (state.revealedId === id) unreveal();
        set({ note: "forgotten" });
        await loadKept();
      }, () => set({ keptError: "change" }));
    },
    askClear: () => set({ clearAsk: true }),
    cancelClear: () => set({ clearAsk: false }),
    clearKept: () => {
      set({ clearAsk: false });
      if (!kept) return;
      void guard(async () => {
        await kept.clear();
        unreveal();
        set({ note: "cleared" });
        await loadKept();
      }, () => set({ keptError: "change" }));
    },
  };
}

/** `createGenerator` for a React view, with its revealed values on a timer. `sources` is read once. */
export function useGenerator(sources: GeneratorSources) {
  const { value: shownValue, secondsLeft, show: showValue, hide: hideValue } = useTimedSecret();
  const { value: shownKept, show: showKeptValue, hide: hideKept } = useTimedSecret();
  const [generator] = useState(() =>
    createGenerator(sources, { hideValue, hideKept, showKept: (value) => void showKeptValue(async () => value) }),
  );
  useEffect(() => generator.start(), [generator]);
  const state = useSyncExternalStore(generator.subscribe, generator.getState);
  const { generate, change, copy, keep, show, forget, askClear, cancelClear, clearKept } = generator;
  const toggleValue = () => {
    if (shownValue !== undefined) hideValue();
    else void showValue(async () => generator.getState().generated?.value ?? "");
  };
  return {
    ...state, secret: isSecretMode(state.settings.mode), usable: usableValue(state), shownValue, secondsLeft, shownKept, toggleValue,
    hideKept, generate, change, copy, keep, show, forget, askClear, cancelClear, clearKept,
  };
}
