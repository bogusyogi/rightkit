import { expect, it, vi } from "vitest";
import { createPairingRequests } from "../src/devicesPage.js";
import { mergeSystemLabels } from "../src/labels.js";

it("merges another language's strings over each section", () => {
  const base = { a: { x: "x", y: "y" }, b: { z: "z" } };
  expect(mergeSystemLabels<typeof base>(base, { a: { y: "Y" } })).toEqual({ a: { x: "x", y: "Y" }, b: { z: "z" } });
});

it("tells every pairing listener until it stops", () => {
  const requests = createPairingRequests();
  const listener = vi.fn();
  const stop = requests.onRequest(listener);
  requests.request();
  stop();
  requests.request();
  expect(listener).toHaveBeenCalledTimes(1);
});
