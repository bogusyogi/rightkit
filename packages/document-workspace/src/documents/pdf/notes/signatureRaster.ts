// Turns drawn signature strokes into a transparent PNG File. The File is handed to the existing
// image-stamp path (pdfEditor's addImageStamp), so the mark is saved the same way as any picked
// image. The ink is black on purpose: a signature must print dark whatever the app theme is.

import {
  signatureBounds,
  signatureRasterPlan,
  type SignatureStroke,
} from "./signatureInk.js";

const EXPORT_MAX_SCALE = 2;
const INK_WIDTH_PAD_PX = 2.5;
const INK_COLOR = "#000000";

export class SignatureExportError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "SignatureExportError";
  }
}

/** Renders the strokes to a PNG File. Rejects with a plain-English error when nothing can be made. */
export async function renderSignaturePng(
  strokes: readonly SignatureStroke[],
): Promise<File> {
  const bounds = signatureBounds(strokes);
  if (bounds === null) {
    throw new SignatureExportError("Draw a signature before placing it.");
  }
  const plan = signatureRasterPlan(bounds, EXPORT_MAX_SCALE);
  const canvas = document.createElement("canvas");
  canvas.width = plan.width;
  canvas.height = plan.height;
  const context = canvas.getContext("2d");
  if (!context) {
    throw new SignatureExportError("This screen could not prepare the signature image.");
  }
  context.setTransform(plan.scale, 0, 0, plan.scale, -plan.originX * plan.scale, -plan.originY * plan.scale);
  context.strokeStyle = INK_COLOR;
  context.fillStyle = INK_COLOR;
  context.lineWidth = INK_WIDTH_PAD_PX;
  context.lineCap = "round";
  context.lineJoin = "round";
  for (const stroke of strokes) {
    const [first, ...rest] = stroke;
    if (first === undefined) continue;
    if (rest.length === 0) {
      // A single touch is a dot, not a line with no length.
      context.beginPath();
      context.arc(first.x, first.y, INK_WIDTH_PAD_PX / 2, 0, Math.PI * 2);
      context.fill();
      continue;
    }
    context.beginPath();
    context.moveTo(first.x, first.y);
    for (const point of rest) context.lineTo(point.x, point.y);
    context.stroke();
  }
  const blob = await new Promise<Blob | null>((resolve) => {
    canvas.toBlob((result) => resolve(result), "image/png");
  });
  if (blob === null) {
    throw new SignatureExportError("The signature image could not be created.");
  }
  return new File([blob], "signature.png", { type: "image/png" });
}
