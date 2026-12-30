// Instantiates the core, built from crates/rightkit-vault-extension-wasm. The calls that answer with a promise load it
// themselves. The rule functions that answer at once need `await loadCore()` first.
import init, * as core from "./pkg/core.js";
import { Refusal } from "./refusal.js";

export { core };

let loaded = false;
let loading: Promise<void> | undefined;

function ready(): void {
  core.set_errors(
    (code: string) => new Refusal(code),
    (error: unknown) => (error instanceof Refusal ? error.code : undefined),
  );
  loaded = true;
}

export function loadCore(): Promise<void> {
  loading ??= init().then(ready);
  return loading;
}

// For a host that already holds the bytes of core_bg.wasm, such as a test under Node.
export function loadCoreSync(module: BufferSource | WebAssembly.Module): void {
  core.initSync({ module });
  ready();
  loading = Promise.resolve();
}

// Makes a value that needs the core, at once when it is loaded, and hands it to each use in the order asked. A browser
// delivers the event that woke a worker only to listeners added at once, so listeners are added before the core is here.
export function whenCore<T>(make: () => T): (use: (value: T) => void, failed?: (error: unknown) => void) => void {
  let made: { value: T } | undefined;
  if (loaded) made = { value: make() };
  const later = made ? undefined : loadCore().then(() => (made = { value: make() }));
  return (use, failed) => {
    if (made) use(made.value);
    else void later?.then(({ value }) => use(value), failed);
  };
}
