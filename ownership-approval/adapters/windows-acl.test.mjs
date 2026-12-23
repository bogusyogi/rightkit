import assert from "node:assert/strict";
import test from "node:test";
import { evaluateWindowsAcl } from "../trust-schema.mjs";

const TRUSTED_INSTALLER = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const USERS = "S-1-5-32-545";
const AUTHENTICATED_USERS = "S-1-5-11";
const ace = (identitySID, mask, propagationFlags = 0) => ({ identitySID, type: "Allow", mask, propagationFlags });
const item = (target, access) => ({ path: target, ownerSID: TRUSTED_INSTALLER, ownerName: "NT SERVICE\\TrustedInstaller", attributes: "Directory", directory: true, nonempty: true, elevated: false, access });

test("native Windows read masks & documented ancestor-create masks pass without accepting write authority", () => {
  const readMask = 0x001200a9;
  const ancestorMask = 278;
  for (const [target, sid, mask] of [
    ["C:\\", AUTHENTICATED_USERS, 4],
    ["C:\\ProgramData", USERS, ancestorMask],
    ["C:\\Program Files\\Orthic Labs\\RightKit", USERS, readMask],
  ]) {
    const result = evaluateWindowsAcl(item(target, [ace(sid, mask)]), { target });
    assert.deepEqual(result, { ok: true, problems: [] }, `${target} mask ${mask} is a supported native grant`);
  }
  const isolated = "C:\\Program Files\\Orthic Labs\\RightKit";
  for (const mask of [2, 4, 0x00010000, 0x40000000, 0x10000000, 0x04000000]) {
    const result = evaluateWindowsAcl(item(isolated, [ace(USERS, mask)]), { target: isolated });
    assert.equal(result.ok, false, `untrusted writable/unknown mask ${mask} must be rejected`);
  }
  assert.equal(evaluateWindowsAcl(item(isolated, [ace(USERS, 0x40000000, 2)]), { target: isolated }).ok, true, "InheritOnly ACE does not grant access to current object");
});
