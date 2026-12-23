import { test } from "node:test";
import assert from "node:assert/strict";
import { Kbd } from "./react.js";

test("Kbd renders one kbd per key and reads the chord aloud, with an app override", () => {
  const rendered = Kbd({ chord: "mod+space", platform: "macos", gap: 6 }) as any;
  assert.equal(rendered.type, "span");
  assert.equal(rendered.props["aria-label"], "⌘ + Space");
  assert.deepEqual(rendered.props.style, { "--rightkit-kbd-gap": "6px" });
  assert.deepEqual(rendered.props.children.map((child: any) => child.type), ["kbd", "kbd"]);
  const named = Kbd({ chord: "mod+space", platform: "windows", ariaLabel: "Start or stop recording" }) as any;
  assert.equal(named.props["aria-label"], "Start or stop recording");
});
