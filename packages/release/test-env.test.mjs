import assert from "node:assert/strict";
import test from "node:test";
import { testProgramEnv } from "./test-env.mjs";

test("a test program gets the caller's environment without any credential-named variable, in either case of the name", () => {
  const env = { PATH: "/bin", CARGO_REGISTRY_TOKEN: "x", AZURE_CLIENT_SECRET: "x", MY_PASSWORD: "x", OPENAI_API_KEY: "x", SIGNING_PRIVATE_KEY: "x", github_token: "x", HOME: "/h" };
  const kept = { PATH: "/bin", HOME: "/h", RIGHTKIT_ISOLATED_CHECKOUT: "1", CARGO_TERM_COLOR: "never" };
  assert.deepEqual(testProgramEnv(env, false), { ...kept, RIGHTKIT_REQUIRE_ASSETS: "1" });
  assert.deepEqual(testProgramEnv(env, true), { ...kept, RIGHTKIT_REQUIRE_ASSETS: "0" });
});
