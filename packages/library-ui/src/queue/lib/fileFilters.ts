import mediaTypes from "../generated/media-types.json" with { type: "json" };

// Extensions come from the Rust table in crates/detect (media_types.rs), so the
// picker can never lag behind what pasting accepts.
/** The file extensions the queue accepts; the host names the filter of its file picker. */
export const MEDIA_IMAGE_PDF_EXTENSIONS: string[] = [
  ...mediaTypes.video,
  ...mediaTypes.audio,
  ...mediaTypes.image,
  ...mediaTypes.document,
];
