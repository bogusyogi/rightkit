import { runInMacAquaSession } from "./macos-aqua-runner.mjs";

// Set in the relayed run, so it never relays again.
export const RELAYED = "RIGHT_RELEASE_UPLOAD_RELAYED";
const CREDENTIAL_ENV = ["CLOUDFLARE_API_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"];
const SECRET_NAME = /TOKEN|SECRET|PASSWORD|PASSPHRASE|CREDENTIAL|_KEY$/i;
// Stopping an upload half way is worse than waiting for it.
const UPLOAD_TIMEOUT_MS = 2 * 60 * 60 * 1000;

/** An SSH login on a Mac cannot open the login keychain, which holds the upload credentials. */
export function needsMacDesktopSession({ platform = process.platform, env = process.env } = {}) {
  return platform === "darwin"
    && Boolean(env.SSH_CONNECTION || env.SSH_CLIENT || env.SSH_TTY)
    && !env[RELAYED]
    && !CREDENTIAL_ENV.some((name) => env[name]);
}

/** Runs this same upload command in the user's logged-in desktop session and returns its exit code. No secret is
 *  handed over: the relayed run reads its own from the keychain. */
export function relayUpload({ script, args, cwd = process.cwd(), env = process.env, run = runInMacAquaSession, out = process.stdout, err = process.stderr }) {
  const kept = Object.fromEntries(Object.entries(env).filter(([name]) => !name.startsWith("SSH_") && !SECRET_NAME.test(name)));
  err.write("right-release upload: started over SSH, so it runs in this Mac's desktop session; its output follows when it ends\n");
  const result = run({ command: process.execPath, args: [script, ...args], cwd, env: { ...kept, [RELAYED]: "1" }, timeoutMs: UPLOAD_TIMEOUT_MS });
  if (result.stdout) out.write(result.stdout);
  if (result.stderr) err.write(result.stderr);
  if (result.error) err.write(`right-release upload: ${result.error.message}\n`);
  return result.error || result.signal ? 1 : result.status ?? 1;
}
