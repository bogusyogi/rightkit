import { test } from "node:test";
import assert from "node:assert/strict";
import { elementRect, Kbd, Wordmark } from "./react.js";

test("Wordmark is an image named by the host that draws the host's outlines", () => {
  const rendered = Wordmark({ name: "Product", viewBox: "0 -870 2000 1000", width: "2em", height: "1em", paths: ["M0 0H1Z"], accentPaths: ["M2 0H3Z"], accent: "var(--brand)" }) as any;
  assert.equal(rendered.props.role, "img");
  assert.equal(rendered.props["aria-label"], "Product");
  assert.deepEqual(rendered.props.style, { display: "block", width: "2em", height: "1em" });
  const [ink, accent] = rendered.props.children;
  assert.deepEqual(ink.props.children.map((child: any) => child.props.d), ["M0 0H1Z"]);
  assert.deepEqual(accent.props.style, { fill: "var(--brand)" });
  assert.deepEqual(accent.props.children.map((child: any) => child.props.d), ["M2 0H3Z"]);
});

test("Kbd renders one kbd per key and reads the chord aloud, with an app override", () => {
  const rendered = Kbd({ chord: "mod+space", platform: "macos", gap: 6 }) as any;
  assert.equal(rendered.type, "span");
  assert.equal(rendered.props["aria-label"], "⌘ + Space");
  assert.deepEqual(rendered.props.style, { "--rightkit-kbd-gap": "6px" });
  assert.deepEqual(rendered.props.children.map((child: any) => child.type), ["kbd", "kbd"]);
  const named = Kbd({ chord: "mod+space", platform: "windows", ariaLabel: "Start or stop recording" }) as any;
  assert.equal(named.props["aria-label"], "Start or stop recording");
});

test("elementRect rounds a box to window pixels and reports nothing without area", () => {
  assert.deepEqual(elementRect({ left: 10.4, top: 20.6, width: 300.2, height: 150.5 }), { x: 10, y: 21, width: 300, height: 151 });
  assert.equal(elementRect({ left: 0, top: 0, width: 0.4, height: 100 }), null);
  assert.equal(elementRect({ left: 0, top: 0, width: 100, height: 0.2 }), null);
});
