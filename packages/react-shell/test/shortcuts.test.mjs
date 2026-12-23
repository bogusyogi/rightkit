import { test } from "node:test";
import assert from "node:assert/strict";
import { canonicalChord, chordFromEvent, createShortcutRegistry, eventMatchesShortcutPrefix, isShortcutPrefixHeld } from "../dist/shortcuts.js";

/** A keydown-shaped object: `handle` reads only these fields and calls `preventDefault`. */
function keyEvent({ key, ctrl = false, meta = false, alt = false, shift = false, composing = false, prevented = false, target = null }) {
  return {
    key, code: "", ctrlKey: ctrl, metaKey: meta, altKey: alt, shiftKey: shift, isComposing: composing, defaultPrevented: prevented, target,
    preventDefault() {
      this.defaultPrevented = true;
    },
  };
}

function fixture(platform, defs) {
  const registry = createShortcutRegistry({ platform });
  const runs = new Map();
  for (const def of defs) {
    runs.set(def.id, 0);
    registry.register({ ...def, run: () => void runs.set(def.id, runs.get(def.id) + 1) });
  }
  return { registry, runs: (id) => runs.get(id) };
}

test("composing and already-prevented events are ignored unless a shortcut opts in", () => {
  const plain = fixture("windows", [{ id: "save", chord: "mod+s", label: "Save" }]);
  assert.equal(plain.registry.handle(keyEvent({ key: "s", ctrl: true, composing: true })), false);
  assert.equal(plain.registry.handle(keyEvent({ key: "s", ctrl: true, prevented: true })), false);
  assert.equal(plain.runs("save"), 0);

  const composing = fixture("windows", [
    { id: "save", chord: "mod+s", label: "Save", allowComposing: true },
    { id: "open", chord: "mod+o", label: "Open" },
  ]);
  assert.equal(composing.registry.handle(keyEvent({ key: "s", ctrl: true, composing: true })), true);
  assert.equal(composing.registry.handle(keyEvent({ key: "o", ctrl: true, composing: true })), false);
  assert.equal(composing.runs("save"), 1);
  assert.equal(composing.runs("open"), 0);

  const prevented = fixture("windows", [{ id: "close", chord: "mod+w", label: "Close", allowDefaultPrevented: true }]);
  assert.equal(prevented.registry.handle(keyEvent({ key: "w", ctrl: true, prevented: true })), true);
  assert.equal(prevented.runs("close"), 1);
});

test("ctrlormeta takes exactly one of Ctrl or Meta on every platform, and stays distinct from mod", () => {
  for (const platform of ["macos", "windows"]) {
    const { registry, runs } = fixture(platform, [{ id: "find", chord: "CtrlOrMeta+K", label: "Find" }]);
    assert.equal(registry.handle(keyEvent({ key: "k", ctrl: true })), true);
    assert.equal(registry.handle(keyEvent({ key: "k", meta: true })), true);
    assert.equal(registry.handle(keyEvent({ key: "k" })), false);
    assert.equal(registry.handle(keyEvent({ key: "k", ctrl: true, meta: true })), false);
    assert.equal(runs("find"), 2);
  }
  assert.equal(canonicalChord("CtrlOrMeta+K"), "ctrlormeta+k");
  assert.notEqual(canonicalChord("ctrlormeta+k"), canonicalChord("mod+k"));
});

test("in a text field a modifier chord fires and a bare key does not", () => {
  const { registry, runs } = fixture("windows", [
    { id: "a", chord: "ctrlormeta+k", label: "A" },
    { id: "b", chord: "e", label: "B" },
  ]);
  const field = { closest: () => ({}) };
  assert.equal(registry.handle(keyEvent({ key: "k", ctrl: true, target: field })), true);
  assert.equal(registry.handle(keyEvent({ key: "e", target: field })), false);
  assert.equal(runs("a"), 1);
  assert.equal(runs("b"), 0);
});

test("modifiers match exactly unless the shortcut ignores extra ones", () => {
  const strict = fixture("windows", [{ id: "q", chord: "ctrl+k", label: "K" }]);
  assert.equal(strict.registry.handle(keyEvent({ key: "k", ctrl: true, alt: true })), false);
  assert.equal(strict.registry.handle(keyEvent({ key: "k", ctrl: true, shift: true })), false);
  assert.equal(strict.runs("q"), 0);

  // AltGr reports Ctrl+Alt.
  const loose = fixture("windows", [{ id: "q", chord: "ctrl+k", label: "K", ignoreExtraModifiers: true }]);
  assert.equal(loose.registry.handle(keyEvent({ key: "k", ctrl: true, alt: true })), true);
  assert.equal(loose.registry.handle(keyEvent({ key: "k" })), false);
  assert.equal(loose.registry.handle(keyEvent({ key: "j", ctrl: true, shift: true })), false);
  assert.equal(loose.runs("q"), 1);

  const esc = fixture("macos", [{ id: "esc", chord: "esc", label: "Close", ignoreExtraModifiers: true }]);
  assert.equal(esc.registry.handle(keyEvent({ key: "Escape", shift: true })), true);
  assert.equal(esc.registry.handle(keyEvent({ key: "Escape", meta: true, alt: true })), true);
});

test("the digit pseudo-key needs the held modifier", () => {
  const { registry, runs } = fixture("windows", [{ id: "tab", chord: "mod+digit", label: "Switch tab" }]);
  assert.equal(registry.handle(keyEvent({ key: "3", ctrl: true })), true);
  assert.equal(registry.handle(keyEvent({ key: "a", ctrl: true })), false);
  assert.equal(registry.handle(keyEvent({ key: "3" })), false);
  assert.equal(runs("tab"), 1);
});

test("conflicts: a one-press chord that starts a sequence, and two ids on one chord", () => {
  const prefix = fixture("windows", [{ id: "a", chord: "g", label: "A" }, { id: "b", chord: "g i", label: "B" }]);
  assert.deepEqual(prefix.registry.conflicts(), [{ chord: "g", ids: ["a", "b"], kind: "prefix" }]);
  const exact = fixture("windows", [{ id: "a", chord: "mod+k", label: "A" }, { id: "b", chord: "mod+k", label: "B" }]);
  assert.deepEqual(exact.registry.conflicts(), [{ chord: canonicalChord("mod+k"), ids: ["a", "b"], kind: "exact" }]);
});

test("an explicitly unbound shortcut is unassigned until the override is removed", () => {
  const { registry } = fixture("windows", [{ id: "save", chord: "mod+s", label: "Save" }]);
  registry.setOverrides({ save: null });
  let [info] = registry.list();
  assert.deepEqual([info.unassigned, info.chords, info.overridden], [true, [], true]);
  registry.setOverrides({});
  [info] = registry.list();
  assert.deepEqual([info.unassigned, info.chords], [false, ["mod+s"]]);
});

test("nothing dispatches while suspended", () => {
  const { registry, runs } = fixture("windows", [{ id: "save", chord: "mod+s", label: "Save" }]);
  registry.suspend();
  assert.equal(registry.isSuspended(), true);
  assert.equal(registry.handle(keyEvent({ key: "s", ctrl: true })), false);
  registry.resume();
  assert.equal(registry.handle(keyEvent({ key: "s", ctrl: true })), true);
  assert.equal(runs("save"), 1);
});

test("a chord is read from a keydown in the registry vocabulary, by physical key under Option", () => {
  const chord = (key, code, platform, mods = {}) =>
    chordFromEvent({ key, code, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...mods }, platform);
  assert.equal(chord("P", "KeyP", "windows", { ctrlKey: true, shiftKey: true }), "mod+shift+p");
  assert.equal(chord("s", "KeyS", "macos", { metaKey: true }), "mod+s");
  assert.equal(chord("Shift", "ShiftLeft", "macos", { shiftKey: true }), null);
  assert.equal(chord("?", "Slash", "windows", { shiftKey: true }), "?");
  assert.equal(chord("Ω", "KeyZ", "macos", { altKey: true }), "alt+z");
});

test("held-modifier prefix: held set, event match, and release cancels", () => {
  const held = new Set(["control"]);
  const mods = { metaKey: false, ctrlKey: true, shiftKey: false, altKey: false };
  assert.equal(isShortcutPrefixHeld("mod", held, "windows"), true);
  assert.equal(isShortcutPrefixHeld("mod", held, "macos"), false);
  assert.equal(isShortcutPrefixHeld("mod", new Set(["meta"]), "macos"), true);
  assert.equal(isShortcutPrefixHeld("mod+shift", held, "windows"), false);
  assert.equal(isShortcutPrefixHeld("g i", held, "windows"), false);
  assert.equal(eventMatchesShortcutPrefix(mods, "mod", held, "windows"), true);
  assert.equal(eventMatchesShortcutPrefix({ ...mods, shiftKey: true }, "mod", held, "windows"), false);
  assert.equal(eventMatchesShortcutPrefix({ ...mods, ctrlKey: false, metaKey: true }, "mod", held, "windows"), false);
  held.delete("control");
  assert.equal(isShortcutPrefixHeld("mod", held, "windows"), false);
});
