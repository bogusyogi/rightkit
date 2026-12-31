// A hidden test session: a press on the title bar must not start a native drag, which brings the hidden window to the
// front on Windows. The area counts as no drag region while Tauri's own handler looks; the page gets the press as always.
(() => {
  const NAME = "data-tauri-drag-region";
  const off = (event) => {
    for (const at of event.composedPath()) {
      const value = at instanceof Element ? at.getAttribute(NAME) : null;
      if (value === null || value === "false") continue;
      at.setAttribute(NAME, "false");
      setTimeout(() => at.setAttribute(NAME, value));
    }
  };
  window.addEventListener("mousedown", off, true);
  window.addEventListener("mouseup", off, true);
})();
