import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";

// The source is TypeScript that imports its neighbours as `.js`; no build is needed to read it.
registerHooks({
  resolve(specifier, context, next) {
    try { return next(specifier, context); }
    catch (error) {
      if (specifier.startsWith(".") && specifier.endsWith(".js")) return next(`${specifier.slice(0, -3)}.ts`, context);
      throw error;
    }
  },
});
const { unreceiptedPoliciesModule } = await import("../src/tooling.ts");

const served = () => {
  const plugin = unreceiptedPoliciesModule({ name: "legal", moduleId: "virtual:legal", productName: "PostRight", acceptanceVersion: "postright-legal-1" });
  assert.equal(plugin.resolveId("other"), null);
  assert.equal(plugin.load("virtual:legal"), null, "only the resolved id is served");
  return plugin.load(plugin.resolveId("virtual:legal"));
};
const exported = (source, name) => JSON.parse(new RegExp(`^export const ${name} = (.*);$`, "m").exec(source)[1]);

// The value the app's users agreed to under @rightkit/legal 0.6.3. A change here asks every one of them to agree again:
// it is right only when the policy text was meant to change.
test("serves the three exports with the digest existing agreements were recorded under", () => {
  const source = served();
  assert.deepEqual(source.split("\n").map((line) => line.split(" ")[2]), ["LEGAL_DOCUMENTS", "LEGAL_VERSION", "LEGAL_DOCUMENTS_HASH"]);
  assert.equal(exported(source, "LEGAL_VERSION"), "postright-legal-1");
  assert.equal(exported(source, "LEGAL_DOCUMENTS_HASH"), "faf8cd266a8e9eaaced7bfeb603177f32908022068f5db44aa0decef866ed81b");
  assert.deepEqual(exported(source, "LEGAL_DOCUMENTS").map((d) => Object.keys(d)), Array(4).fill(["title", "content"]));
});
