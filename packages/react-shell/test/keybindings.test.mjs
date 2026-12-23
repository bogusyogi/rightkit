import { test } from "node:test";
import assert from "node:assert/strict";
import { resolveShellKeybindings } from "../dist/react/provider.js";

test("shell chords: built-in defaults, per-chord override or disable, legacy props below keybindings", () => {
  assert.deepEqual(resolveShellKeybindings({}), { palette: "mod+k", help: "?", sidebar: "mod+\\" });
  assert.deepEqual(resolveShellKeybindings({ keybindings: { palette: "mod+shift+k", help: false, sidebar: "mod+b" } }), {
    palette: "mod+shift+k",
    help: false,
    sidebar: "mod+b",
  });
  assert.deepEqual(resolveShellKeybindings({ paletteChord: false, helpChord: "mod+/" }), { palette: false, help: "mod+/", sidebar: "mod+\\" });
  assert.equal(resolveShellKeybindings({ keybindings: { palette: "mod+p" }, paletteChord: "mod+k" }).palette, "mod+p");
});
