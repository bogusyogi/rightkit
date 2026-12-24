import JSZip from "jszip";
import {
  assertDocxWithinBudget,
  DocxBudgetError,
  DOCX_MAX_ENTRY_BYTES,
  DOCX_MAX_RATIO,
  DOCX_MAX_UNCOMPRESSED_BYTES,
  DOCX_RATIO_FLOOR_BYTES,
} from "./docxBudget.js";

/** JSZip's public chunked read, which its type definitions leave out. */
type StreamedPart = JSZip.JSZipObject & {
  internalStream(type: "uint8array"): JSZip.JSZipStreamHelper<Uint8Array>;
};

/** The declared-size budget, then every part inflated in chunks that are counted and dropped: a
 *  file that declares less than it holds is stopped at the limit, before anything reads a part
 *  whole. Malformed input is left for the editor to report. */
export async function assertDocxSafeToExpand(
  buffer: ArrayBuffer,
  maxPartBytes: number = DOCX_MAX_ENTRY_BYTES,
  maxBytes: number = Math.min(
    DOCX_MAX_UNCOMPRESSED_BYTES,
    Math.max(DOCX_RATIO_FLOOR_BYTES, buffer.byteLength * DOCX_MAX_RATIO),
  ),
): Promise<void> {
  assertDocxWithinBudget(buffer);
  let zip: JSZip;
  try {
    zip = await JSZip.loadAsync(buffer);
  } catch {
    return;
  }
  let total = 0;
  for (const part of Object.values(zip.files) as StreamedPart[]) {
    if (part.dir) continue;
    await new Promise<void>((resolve, reject) => {
      let size = 0;
      const stream = part.internalStream("uint8array");
      stream
        .on("data", (chunk) => {
          size += chunk.length;
          total += chunk.length;
          if (size <= maxPartBytes && total <= maxBytes) return;
          stream.pause();
          reject(new DocxBudgetError("this Word document expands far beyond its size; refusing to expand it"));
        })
        .on("error", () => resolve())
        .on("end", () => resolve())
        .resume();
    });
  }
}
