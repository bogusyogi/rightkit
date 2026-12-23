// The designated requirement a development-signed macOS binary must carry (rightkit#1303). The `sign` suite step that
// also used it was deleted in e6982603d; this is what is left of it.
import assert from "node:assert/strict";
import test from "node:test";
import { MacosDevelopmentSigningError, expectedDesignatedRequirement } from "./development-signing.mjs";
import { SIGN_TEAM } from "./suite-signing-policy.mjs";

test("mac: the designated requirement is the release-shaped one, with the team quoted because it starts with a digit", () => {
  assert.equal(expectedDesignatedRequirement("a.b", "6KLGD3LLKF"), 'identifier "a.b" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ and certificate leaf[subject.OU] = "6KLGD3LLKF"');
  assert.match(expectedDesignatedRequirement("a.b", "H7L2FQ3UA5"), /leaf\[subject\.OU\] = H7L2FQ3UA5$/);
  assert.throws(() => expectedDesignatedRequirement("a b", SIGN_TEAM), MacosDevelopmentSigningError);
  assert.throws(() => expectedDesignatedRequirement("a.b", "short"), MacosDevelopmentSigningError);
});
