// Typed wrappers for the image viewer's native commands (crates/rightkit-document-workspace/src/
// image_commands.rs). Each call names the path; the host grants it before any byte is read.
import { invoke } from "@rightkit/document-core/state/shellClient";

/** Snake-case payload of `image_view`, as Rust serializes it. */
interface ImageViewWire {
  width: number;
  height: number;
  source_width: number;
  source_height: number;
  png_base64: string;
}

/** Camera details as `image_camera_details` returns them. Every field is optional. */
export interface CameraDetailsWire {
  make: string | null;
  model: string | null;
  lens: string | null;
  captured_at: string | null;
  exposure: string | null;
  aperture: string | null;
  iso: number | null;
  focal_length: string | null;
}

export interface GeoPointWire {
  latitude: number;
  longitude: number;
}

export interface ImagePixelSize {
  width: number;
  height: number;
}

/** A PNG at the requested size, ready for an `<img src>`. */
export interface ImageViewResult {
  dataUrl: string;
  /** Pixel size of the PNG. */
  size: ImagePixelSize;
  /** Pixel size of the source file's image. */
  sourceSize: ImagePixelSize;
}

/** Decode a granted image to a PNG whose longest edge is at most `maxEdge` pixels. */
export async function decodeImageView(path: string, maxEdge: number): Promise<ImageViewResult> {
  const wire = await invoke<ImageViewWire>("image_view", { path, maxEdge });
  return {
    dataUrl: `data:image/png;base64,${wire.png_base64}`,
    size: { width: wire.width, height: wire.height },
    sourceSize: { width: wire.source_width, height: wire.source_height },
  };
}

/** Camera details of a granted image. Read only; empty fields mean the file did not record them. */
export function readCameraDetails(path: string): Promise<CameraDetailsWire> {
  return invoke<CameraDetailsWire>("image_camera_details", { path });
}

/** The image's GPS position, or null when it has none. Call only when the user asks for it. */
export function readImageLocation(path: string): Promise<GeoPointWire | null> {
  return invoke<GeoPointWire | null>("image_location", { path });
}

/** A plain-words message for a command failure. The host returns `{ code, message }` objects. */
export function imageErrorMessage(error: unknown): string {
  if (typeof error === "object" && error !== null && "message" in error) {
    const message = (error as { message: unknown }).message;
    if (typeof message === "string" && message.trim()) return message;
  }
  if (typeof error === "string" && error.trim()) return error;
  return "This image could not be opened.";
}
