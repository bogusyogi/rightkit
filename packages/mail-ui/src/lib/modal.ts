// The one answer to "is a modal dialog open". Every package shortcut asks it before firing.
// RightKit's modals and a host's own mark their surface aria-modal; a dialog a host draws over
// useDialogModel counts as open whether or not its markup says so.
let dialogRequested = false;

export function setDialogRequested(open: boolean): void {
  dialogRequested = open;
}

export function modalOpen(): boolean {
  return dialogRequested || (typeof document !== "undefined" && document.querySelector('[aria-modal="true"]') !== null);
}
