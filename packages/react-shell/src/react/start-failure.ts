// A shell may show the window before the page runs, so a start that fails has to say so in that window.

/** Writes the host's words into the mount element (or the element with that id, default `root`) as an alert. */
export function showStartFailure(root: HTMLElement | string | undefined, message: string): void {
  const element = typeof root === "object" ? root : document.getElementById(root ?? "root");
  if (!element) return;
  element.setAttribute("role", "alert");
  element.textContent = message;
}
