// Built-in markup that apps style against; added props must not change the default output.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { blurThen, FuseCurves, Titlebar } from "../dist/react/layout.js";
import { SegmentedControl, Select, Toggle } from "../dist/react/ui.js";

const noop = () => undefined;
const html = (node) => renderToStaticMarkup(node);
const adapter = { minimize: async () => {}, toggleMaximize: async () => {}, close: async () => {} };
const bar = (extra) => html(h(Titlebar, { platform: "windows", windowControls: adapter, title: "Doc", ...extra }));
const i = (text) => h("i", null, text);

test("Toggle and SegmentedControl: default markup, and className only on the root", () => {
  assert.equal(
    html(h(Toggle, { checked: true, label: "Wi-Fi", onChange: noop })),
    '<button type="button" role="switch" aria-checked="true" aria-label="Wi-Fi" class="rk-toggle"><span class="rk-toggle__knob"></span></button>',
  );
  assert.ok(html(h(Toggle, { checked: false, label: "x", onChange: noop, className: "mine" })).includes('class="rk-toggle mine"'));
  const options = [{ value: "a", label: "A" }, { value: "b", label: "B" }];
  assert.equal(
    html(h(SegmentedControl, { value: "a", options, onChange: noop, label: "Mode" })),
    '<div class="rk-seg" role="radiogroup" aria-label="Mode"><button type="button" role="radio" aria-checked="true" class="rk-seg__item is-on">A</button><button type="button" role="radio" aria-checked="false" class="rk-seg__item">B</button></div>',
  );
  const wide = html(h(SegmentedControl, { value: "b", options, onChange: noop, label: "Mode", className: "wide" }));
  assert.ok(wide.startsWith('<div class="rk-seg wide" '));
  assert.equal(wide.match(/wide/g).length, 1);
});

test("Titlebar: header root, caption buttons on Windows only", () => {
  const out = bar();
  assert.ok(out.startsWith('<header class="rk-top" data-tauri-drag-region="true">'));
  assert.ok(out.includes('<button type="button" class="rk-caption__btn" title="Minimize window" aria-label="Minimize window">'));
  assert.ok(out.includes('class="rk-caption__btn rk-caption__close" title="Close window" aria-label="Close window"'));
  assert.equal(bar({ platform: "macos" }).includes("rk-caption"), false);
});

test("Titlebar: per-button classes and titles; aria-label stays when a title is removed", () => {
  const classed = bar({ captionButtonClasses: { minimize: "m", maximize: "x", close: "c" } });
  for (const part of ['class="rk-caption__btn m"', 'class="rk-caption__btn x"', 'class="rk-caption__btn rk-caption__close c"']) {
    assert.ok(classed.includes(part), part);
  }
  const titled = bar({ captionTitles: { minimize: "Min", close: false } });
  assert.ok(titled.includes('title="Min" aria-label="Minimize window"'));
  assert.match(titled, /class="rk-caption__btn rk-caption__close" aria-label="Close window"/);
  const none = bar({ captionTitles: false });
  assert.equal(none.includes("title="), false);
  assert.ok(none.includes('aria-label="Minimize window"'));
});

test("Titlebar: custom glyphs replace only what is given; restore shows while maximized", () => {
  const all = bar({ captionGlyphs: { minimize: i("m"), maximize: i("x"), restore: i("r"), close: i("c") } });
  assert.equal(/<rect|<path/.test(all), false);
  const one = bar({ captionGlyphs: { close: i("c") } });
  assert.ok(one.includes("<i>c</i>") && one.includes('<rect x="0" y="4.5"') && one.includes('<rect x="0.5" y="0.5"'));
  const glyphs = { maximize: i("max"), restore: i("rest") };
  assert.ok(bar({ captionGlyphs: glyphs }).includes("<i>max</i>"));
  assert.ok(bar({ captionGlyphs: glyphs, maximized: true }).includes("<i>rest</i>"));
  assert.ok(bar({ captionGlyphs: { maximize: i("max") }, maximized: true }).includes("<i>max</i>"));
});

test("Titlebar: end wrapper only with end content, and a custom root element keeps the classes", () => {
  const end = html(h(Titlebar, { platform: "linux", end: h("span", null, "E"), slots: { end: "tb-end" } }));
  assert.match(end, /<div class="rk-top__end tb-end" data-tauri-drag-region="true"><span>E<\/span><\/div>/);
  assert.equal(html(h(Titlebar, { platform: "linux", title: "x" })).includes("rk-top__end"), false);
  const div = bar({ as: "div", className: "host" });
  assert.ok(div.startsWith('<div class="rk-top host" data-tauri-drag-region="true">') && div.endsWith("</div>"));
});

test("a caption click drops focus before acting, unless blur is off", () => {
  const click = (...blur) => {
    const calls = [];
    blurThen(async () => void calls.push("run"), ...blur)({ currentTarget: { blur: () => calls.push("blur") } });
    return calls;
  };
  assert.deepEqual(click(), ["blur", "run"]);
  assert.deepEqual(click(false), ["run"]);
});

test("FuseCurves keeps its default vertical markup and positioning", () => {
  assert.equal(
    html(h(FuseCurves)),
    '<svg class="rk-fuse rk-fuse--top" data-rk-fuse="top" aria-hidden="true" focusable="false" width="12" height="12" viewBox="0 0 12 12" style="position:absolute;right:0;top:-12px;width:12px;height:12px;pointer-events:none"><path d="M12 0V12H0A12 12 0 0 0 12 0Z"></path></svg><svg class="rk-fuse rk-fuse--bottom" data-rk-fuse="bottom" aria-hidden="true" focusable="false" width="12" height="12" viewBox="0 0 12 12" style="position:absolute;right:0;bottom:-12px;width:12px;height:12px;pointer-events:none;transform:scaleY(-1)"><path d="M12 0V12H0A12 12 0 0 0 12 0Z"></path></svg>',
  );
});

test("Select: a group is a real optgroup with its heading, not a disabled option", () => {
  const options = [{ value: "c", label: "C:" }, { label: "Network drives", options: [{ value: "z", label: "Z:" }] }];
  assert.equal(
    html(h(Select, { value: "z", options, onChange: noop, label: "Volume" })),
    '<select class="rk-select" aria-label="Volume"><option value="c">C:</option><optgroup label="Network drives"><option value="z" selected="">Z:</option></optgroup></select>',
  );
});
