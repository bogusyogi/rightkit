import assert from "node:assert/strict";
import test from "node:test";
import { admitHookString, admitInvocation } from "./pipeline-admission.mjs";

const admitted = (text, scripts) => admitHookString(text, { scripts });

test("rightkit-gate install-hook is gone: refused bare, through pnpm exec, as an invocation and as an app's prepare script; --version is admitted", () => {
  for (const result of [
    admitted("rightkit-gate install-hook"),
    admitted("pnpm exec rightkit-gate install-hook"),
    admitInvocation({ cmd: "rightkit-gate", args: ["install-hook"] }),
    // prepare is an npm lifecycle hook: the alias route refuses it too.
    admitted("pnpm run prepare", { prepare: "rightkit-gate install-hook" }),
  ]) assert.equal(result.admitted, false);
  assert.equal(admitted("rightkit-gate --version").admitted, true);
});

test("rightkit-gate is admitted only for --version: the gate, extra flags and chains stay refused", () => {
  for (const text of ["rightkit-gate", "rightkit-gate --base origin/main", "rightkit-gate install-hook --force", "rightkit-gate check", "pnpm exec rightkit-gate --plan", "pnpm exec rightkit-gate install-hook --force"]) {
    const result = admitted(text);
    assert.equal(result.admitted, false, text);
    assert.equal(result.code, "R1-owner-subcommand", text);
  }
  assert.equal(admitted("rightkit-gate install-hook && echo done").admitted, false);
  assert.equal(admitted("rightkit-gate install-hook; rm -rf .").admitted, false);
});
