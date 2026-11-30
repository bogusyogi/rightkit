export const CREDENTIAL_NAME = /(TOKEN|SECRET|PASSWORD|API_KEY|PRIVATE_KEY)/i;

export function testProgramEnv(env = process.env, assetGated = false) {
  const inherited = Object.fromEntries(Object.entries(env ?? {}).filter(([key]) => !CREDENTIAL_NAME.test(key)));
  return { ...inherited, RIGHTKIT_REQUIRE_ASSETS: assetGated ? "0" : "1", RIGHTKIT_ISOLATED_CHECKOUT: "1", CARGO_TERM_COLOR: "never" };
}

export const testKeyEnv = (programEnv) => Object.entries(programEnv ?? {}).filter(([name, value]) => typeof value === "string" && name !== "RUST_TEST_THREADS").sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
