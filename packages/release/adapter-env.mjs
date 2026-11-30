export const ADAPTER_ENV_VAR = "RUSTRIGHT_ADAPTER_ENV";

export const SIGNING_FILE_ENV = "RIGHTKIT_ANDROID_SIGNING_PROPERTIES";
export const ADAPTER_ENV_SIGNING_FILE = "RK_ADAPTER_ENV_SIGNING_FILE";
export const isSigningFileEnvKey = (key) => String(key).toUpperCase() === SIGNING_FILE_ENV;

export const ADAPTER_ENV_UNSET = "RK_ADAPTER_ENV_UNSET";
export const ADAPTER_ENV_INVALID = "RK_ADAPTER_ENV_INVALID";

export const SIGNING_ENV_PREFIXES = Object.freeze(["TAURI_SIGNING_", "TAURI_PRIVATE_KEY", "TAURI_KEY_PASSWORD"]);
export const ADAPTER_ENV_SIGNING = "RK_ADAPTER_ENV_SIGNING";
export const isSigningEnvKey = (key) => { const upper = String(key).toUpperCase(); return SIGNING_ENV_PREFIXES.some((prefix) => upper.startsWith(prefix)); };

export const QA_HANDOFF_ENV = Object.freeze(["RIGHTKIT_QA_APP_BINARY", "RIGHTKIT_QA_SIGNING_EVIDENCE"]);

function fail(code, message) {
  const error = new Error(`${code}: ${message}`);
  error.code = code;
  throw error;
}

const validName = (name) => typeof name === "string" && name !== "" && !/[,=\0\s]/.test(name);
const validValue = (value) => typeof value === "string" && !value.includes("\0");

export function adapterEnvLaunch(stepEnv) {
  const declared = Object.keys(stepEnv ?? {});
  const handoff = declared.find((name) => isSigningFileEnvKey(name));
  if (handoff !== undefined) fail(ADAPTER_ENV_SIGNING_FILE, `step env ${JSON.stringify(handoff)} is the signing-properties file handoff: its path travels only as the typed signing-file handoff of a native job (native-adapters.mjs nativeSigningFileRefusal), never as an adapter request environment, and no adapter registers it`);
  const material = declared.filter((name) => isSigningEnvKey(name) && String(stepEnv[name] ?? "") !== "");
  if (material.length) fail(ADAPTER_ENV_SIGNING, `step env ${material.map((n) => JSON.stringify(n)).join(", ")} is signing material: it never rides an adapter request (RustRight reserves TAURI_SIGNING_*, TAURI_PRIVATE_KEY and TAURI_KEY_PASSWORD, RK_ADAPTER_ENV_DENIED); signing and the updater seal stay in the provisioned signer session, and a carried Tauri build runs unsigned`);
  const droppedSigning = declared.filter((name) => isSigningEnvKey(name)).sort();
  const names = declared.filter((name) => !isSigningEnvKey(name)).sort();
  const launch = (value) => { if (droppedSigning.length) Object.defineProperty(value, "signingEnvDropped", { value: droppedSigning, enumerable: false }); return value; };
  if (names.length === 0) return launch({});
  for (const name of names) {
    if (!validName(name)) fail(ADAPTER_ENV_INVALID, `step env name ${JSON.stringify(name)} cannot be forwarded to an adapter`);
    const value = stepEnv[name];
    if (value === undefined || value === null) fail(ADAPTER_ENV_UNSET, `step env ${name} is declared but has no value`);
    if (!validValue(String(value))) fail(ADAPTER_ENV_INVALID, `step env ${name} has a value that cannot be forwarded`);
  }
  return launch({ [ADAPTER_ENV_VAR]: names.join(","), ...Object.fromEntries(names.map((name) => [name, String(stepEnv[name])])) });
}
