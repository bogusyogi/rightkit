import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ExtensionRegistry } from "@rightkit/agent-ui-core/extensions/extensionRegistry";
import { ExtensionRegistryProvider } from "@rightkit/agent-ui-core/extensions/ExtensionRegistryProvider";
import { ExtensionSlot } from "@rightkit/agent-ui-core/extensions/ExtensionSlot";

const render = (registry, props) =>
  renderToStaticMarkup(h(ExtensionRegistryProvider, { registry }, h(ExtensionSlot, props)));

test("a slot renders the supplied registry's component with its owner, slot and data", () => {
  const registry = new ExtensionRegistry();
  registry.register({
    name: "demo",
    components: { composer: ({ extensionName, slot, data }) => h("span", null, `${extensionName}|${slot}|${data?.mode}`) },
  });
  assert.match(render(registry, { name: "composer", data: { mode: "compact" } }), /<span>demo\|composer\|compact<\/span>/);
});

test("a slot nothing registered shows its fallback", () => {
  const html = render(new ExtensionRegistry(), { name: "sidebar", fallback: h("span", null, "default sidebar") });
  assert.match(html, /<span>default sidebar<\/span>/);
});

test("a declarative template is projected when no component exists", () => {
  const registry = new ExtensionRegistry();
  registry.setTemplates({ status: { label: "template status" } });
  const html = render(registry, { name: "status", renderTemplate: (template) => h("span", null, template.label) });
  assert.match(html, /<span>template status<\/span>/);
});

test("a registered component resolves and its extension is listed", () => {
  const registry = new ExtensionRegistry();
  const card = () => null;
  registry.register({ name: "demo", components: { "workbench.card": card } });
  assert.equal(registry.resolve("workbench.card"), card);
  assert.deepEqual(registry.list().map((entry) => entry.name), ["demo"]);
});

test("re-registering an extension leaves a slot another extension took over", () => {
  const registry = new ExtensionRegistry();
  const first = () => null;
  const second = () => null;
  registry.register({ name: "one", components: { slot: first } });
  registry.register({ name: "two", components: { slot: second } });
  registry.register({ name: "one", components: { other: first } });
  assert.equal(registry.resolve("slot"), second);
});

test("unregistering an extension removes its slots", () => {
  const registry = new ExtensionRegistry();
  registry.register({ name: "two", components: { slot: () => null } });
  registry.unregister("two");
  assert.equal(registry.resolve("slot"), undefined);
});

test("replacing templates notifies subscribers until they unsubscribe", () => {
  const registry = new ExtensionRegistry();
  let calls = 0;
  const unsubscribe = registry.subscribe(() => (calls += 1));
  registry.setTemplates({ "settings.card": { title: "Settings" } });
  assert.deepEqual(registry.resolveTemplate("settings.card"), { title: "Settings" });
  assert.equal(calls, 1);
  unsubscribe();
  registry.setTemplates({});
  assert.equal(calls, 1);
});

test("the most recently registered layout wins", () => {
  const registry = new ExtensionRegistry();
  const second = { workbench: "second" };
  registry.register({ name: "one", layout: { workbench: "first" } });
  registry.register({ name: "two", layout: second });
  registry.register({ name: "three" });
  assert.equal(registry.primaryLayout(), second);
});

test("an unnamed extension is rejected", () => {
  assert.throws(() => new ExtensionRegistry().register({ name: "" }), /non-empty/);
});
