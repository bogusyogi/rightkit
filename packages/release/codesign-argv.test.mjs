import assert from "node:assert/strict";
import test from "node:test";
import { parseCodesignArgv } from "./codesign-argv.mjs";

test("reading entitlements as XML or DER is a display, run directly", () => {
  for (const argv of [["-d", "--entitlements", "-", "--xml", "/x/A.app"], ["-d", "--entitlements", ":-", "--der", "A.app"], ["-d", "--entitlements", "-", "/x/A.app"]]) {
    assert.equal(parseCodesignArgv(argv, "/x").mode, "display", argv.join(" "));
  }
});

test("the check after signing nested code reaches the signing agent (CodeRight over ssh, 22 December 2026)", () => {
  assert.equal(parseCodesignArgv(["--verify", "--strict", "--all-architectures", "--deep", "--verbose=4", "/x/A.app"], "/x").mode, "verify");
  assert.throws(() => parseCodesignArgv(["--sign", "Developer ID Application: X", "--all-architectures", "/x/a"], "/x"), /Unsupported codesign argv/);
});

test("--xml and --der stay display-only: signing or verifying with them is refused", () => {
  assert.throws(() => parseCodesignArgv(["--sign", "Developer ID Application: X", "--xml", "/x/a"], "/x"), /Unsupported codesign argv/);
  assert.throws(() => parseCodesignArgv(["--verify", "--der", "/x/a"], "/x"), /Unsupported codesign argv/);
  assert.throws(() => parseCodesignArgv(["-d", "--xml=1", "/x/a"], "/x"), /Unsupported codesign argv/);
});
