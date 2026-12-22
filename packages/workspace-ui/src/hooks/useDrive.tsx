import { useDriveActions } from "../models/drive.js";
import { useViewLabels } from "../views/viewLabels.js";
// Shared Drive logic for DriveNav (the contextual sidebar) and DriveView (the
// file grid): the headless `useDriveActions` with this package's view wording.

export { FOLDER_MIME } from "../lib/driveFiles.js";

export function useDrive() {
  return useDriveActions({ labels: useViewLabels() });
}
