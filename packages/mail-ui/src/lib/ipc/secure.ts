import { invoke } from "./invoke.js";

// The licence record and the device identity have no renderer command any more: the licence is the
// native client's (RightKit M12, `rightkit_license_*`, src/lib/license.ts) and the credentials never
// leave the OS credential store. What remains here is the small system-browser and alias surface.

/** Open a web/mailto URL in the system browser (Unsubscribe links, etc.), through the shell. */
export function openExternal(url: string): Promise<void> {
  const target = url.trim();
  // A space can smuggle extra arguments to shell-backed URL handlers on some platforms; the shell
  // command checks the scheme, the length and control characters, not the space.
  if (target.includes(" ")) {
    return Promise.reject("refusing to open a URL containing whitespace or control characters");
  }
  return invoke<void>("rk_shell_open_external", { url: target });
}

export interface SendAsInfo {
  email: string;
  name: string;
  is_default: boolean;
}

/** The account's send-as identities (primary + verified aliases). */
export function listAliases(accountId: string): Promise<SendAsInfo[]> {
  return invoke<SendAsInfo[]>("list_aliases", { accountId });
}
