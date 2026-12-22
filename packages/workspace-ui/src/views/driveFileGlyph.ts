import type { DriveFile } from "../client.js";
import type { WorkspaceIconName } from "../icons.js";
import { driveFileKind, type DriveFileKind } from "../lib/driveFiles.js";

const GLYPHS: Record<DriveFileKind, { icon: WorkspaceIconName; color: string | null }> = {
  folder: { icon: "folder", color: null },
  document: { icon: "doc", color: "#4285F4" },
  spreadsheet: { icon: "doc", color: "#0F9D58" },
  presentation: { icon: "doc", color: "#F4B400" },
  pdf: { icon: "doc", color: "#DB4437" },
  image: { icon: "image", color: null },
  video: { icon: "video", color: null },
  file: { icon: "draft", color: null },
};

/** File-type to recognizable glyph plus Google's semantic color, or null for themed. */
export function fileGlyph(f: DriveFile): { icon: WorkspaceIconName; color: string | null } {
  return { ...GLYPHS[driveFileKind(f)] };
}
