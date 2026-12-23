// macOS: double-click on the title bar zooms the window. Tauri's own handler drops the second click when the
// pointer moves by one pixel or when the native drag of the first click takes its release, and it ignores
// unmarked gaps inside a drag region. This one runs first, counts the presses itself and accepts both.
(function () {
  if (window.top !== window.self) return;
  const ATTR = "data-tauri-drag-region";
  const WITHIN_MS = 500;
  const WITHIN_PX = 5;
  const TAGS = new Set(["A", "BUTTON", "INPUT", "SELECT", "TEXTAREA", "LABEL", "SUMMARY"]);
  const ROLES = new Set(["button", "link", "menuitem", "tab", "checkbox", "radio", "switch", "option", "slider", "textbox", "combobox"]);
  let last = null;
  let armed = null;

  const interactive = (el) =>
    TAGS.has(el.tagName) ||
    ROLES.has(el.getAttribute("role")) ||
    el.isContentEditable ||
    (el.hasAttribute("tabindex") && el.getAttribute("tabindex") !== "-1");

  function onTitlebar(event) {
    for (const el of event.composedPath()) {
      if (!(el instanceof HTMLElement)) continue;
      const attr = el.getAttribute(ATTR);
      if (attr !== null) return attr !== "false";
      if (interactive(el)) return false;
    }
    return false;
  }

  const near = (event, point) =>
    Math.abs(event.screenX - point.x) <= WITHIN_PX && Math.abs(event.screenY - point.y) <= WITHIN_PX;

  window.addEventListener("mousedown", (event) => {
    armed = null;
    if (event.button !== 0 || !onTitlebar(event)) {
      last = null;
      return;
    }
    const press = { x: event.screenX, y: event.screenY, t: event.timeStamp };
    if (last && press.t - last.t <= WITHIN_MS && near(event, last)) {
      last = null;
      armed = press;
      // No second native drag: it would take the release.
      event.preventDefault();
      event.stopImmediatePropagation();
      return;
    }
    last = press;
  }, true);

  window.addEventListener("mouseup", (event) => {
    if (event.button !== 0 || !armed) return;
    const press = armed;
    armed = null;
    event.stopImmediatePropagation();
    if (near(event, press) && onTitlebar(event)) {
      window.__TAURI_INTERNALS__.invoke("plugin:window|internal_toggle_maximize").catch(() => {});
    }
  }, true);
})();
