// For an app's own checks that start a stdio engine: keep the engine's per-user folders inside the run folder.
import { mkdirSync } from "node:fs";
import { join, resolve } from "node:path";

/**
 * Put the OS-discovered per-user folders of a spawned engine inside `runDirInput`. An installed or release engine finds
 * its log and crash folders from these variables, so without this an engine under test writes the real user folder.
 */
export function sandboxOsRoots(env, runDirInput) {
  const home = join(resolve(runDirInput), "os-home");
  const folders = {
    HOME: home,
    USERPROFILE: home,
    APPDATA: join(home, "AppData", "Roaming"),
    LOCALAPPDATA: join(home, "AppData", "Local"),
    XDG_DATA_HOME: join(home, ".local", "share"),
    XDG_CONFIG_HOME: join(home, ".config"),
    XDG_CACHE_HOME: join(home, ".cache"),
  };
  for (const [key, folder] of Object.entries(folders)) {
    mkdirSync(folder, { recursive: true });
    env[key] = folder;
  }
  return env;
}

/** `--data-dir <absolute folder>`, from the variable of the isolated environment that names it. */
export function engineDataDirArgs(env, dataDirName) {
  const dir = env[dataDirName];
  if (!dir) throw new Error(`engine spawn needs ${dataDirName} in the isolated environment`);
  return ["--data-dir", resolve(dir)];
}
