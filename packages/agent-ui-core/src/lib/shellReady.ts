import { commands } from "../host/commands.js";

let announced = false;

export function announceShellReady(): Promise<boolean> {
  if (announced) return Promise.resolve(true);
  announced = true;
  return new Promise<boolean>((resolve) => {
    window.setTimeout(() => {
      commands.shell_ready().then(
        () => resolve(true),
        () => {
          announced = false;
          resolve(false);
        },
      );
    }, 0);
  });
}

/**
 * The loader for the main app. The main window fetches it at once and reports ready when it has arrived; any other
 * window fetches it only if asked.
 */
export function mainAppLoader<Module>(
  isMainWindow: boolean,
  load: () => Promise<Module>,
  announce: () => unknown = announceShellReady,
): () => Promise<Module> {
  if (!isMainWindow) return load;
  const preloaded = load();
  void preloaded.then(() => announce());
  return () => preloaded;
}
